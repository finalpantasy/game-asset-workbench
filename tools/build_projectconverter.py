"""Build the optional REAPER converter from a pinned ProjectConverter release."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
from urllib.request import urlopen
from zipfile import ZipFile


TOOLS = Path(__file__).resolve().parent
COMMIT = "d198808772f0b076d04db022eb8ae7d63a09b537"
SOURCE = (f"https://codeload.github.com/git-moss/ProjectConverter/zip/{COMMIT}",
          "4df4730a8af05e0a04fb15322a9ec3bdafbad81125ec47cbc5f3f031cb534ee0")
MAVEN = ("https://repo.maven.apache.org/maven2/org/apache/maven/apache-maven/3.9.11/apache-maven-3.9.11-bin.zip",
         "0d7125e8c91097b36edb990ea5934e6c68b4440eef4ea96510a0f6815e7eeadb")
JDK = ("https://github.com/adoptium/temurin25-binaries/releases/download/jdk-25.0.5.1%2B2/"
       "OpenJDK25U-jdk_x64_windows_hotspot_25.0.5.1_2.zip",
       "849d380ab0a64d9098e7d3a2de28beb73841c3b255c8284f019ccd8748c5eb5b")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def archive(cache, name, pin):
    path = cache / name
    if not path.exists():
        with TemporaryDirectory(prefix="download-", dir=cache) as folder:
            pending = Path(folder) / name
            with urlopen(pin[0], timeout=60) as response, pending.open("xb") as output:
                shutil.copyfileobj(response, output)
            if digest(pending) != pin[1]:
                raise ValueError(f"Checksum mismatch for {name}")
            pending.rename(path)
    if digest(path) != pin[1]:
        raise ValueError(f"Checksum mismatch for {path}. Use a fresh build cache.")
    return path


def toolchain(cache, name, pin, top, program):
    path = cache / top / program
    if not path.is_file():
        downloaded = archive(cache, name, pin)
        with TemporaryDirectory(prefix="unpack-", dir=cache) as folder, ZipFile(downloaded) as package:
            package.extractall(folder)
            (Path(folder) / top).rename(cache / top)
    return path


def replace(source, pairs):
    code = source.read_text(encoding="utf-8")
    for before, after in pairs:
        if code.count(before) != 1:
            raise ValueError(f"The ProjectConverter patch no longer matches {source.name}")
        code = code.replace(before, after, 1)
    source.write_text(code, encoding="utf-8", newline="\n")


def patch(source):
    formats = source / "src/main/java/de/mossgrabers/projectconverter/format"
    # Supply the same defaults as the GUI without starting the JavaFX toolkit.
    replace(formats / "reaper/ReaperDetector.java", [
        ("final boolean noCompression = this.doNotCompressAudioFiles.isSelected ();",
         "final boolean noCompression = this.doNotCompressAudioFiles != null && this.doNotCompressAudioFiles.isSelected ();"),
        ("final int [] fadeInParams = getIntParams", "final double [] fadeInParams = getDoubleParams"),
        ("final int [] fadeOutParams = getIntParams", "final double [] fadeOutParams = getDoubleParams"),
        ("for (final Point point: envelope.points)",
         "for (final Point point: envelope == null ? List.<Point>of () : envelope.points)"),
        ("Math.min (1, Conversions.valueToDb (volPan[0], 0))", "Conversions.valueToDb (volPan[0], 0)"),
        ("TimeUtils.setTimeUnit (clips, true);", "TimeUtils.setTimeUnit (clips, false);"),
        ("final Markers cueMarkers = new Markers ();",
         "final Markers cueMarkers = new Markers ();\n        TimeUtils.setTimeUnit (cueMarkers, false);"),
        ("private static long getDuration", "private static double getDuration"),
        ("return duration.longValue () * 1000L * 1000L;", "return duration.doubleValue () / 1_000_000;"),
        ('type.getExtension () == "flac"', '"flac".equalsIgnoreCase (type.getExtension ())'),
        ("return (long) (audioFileFormat.getFrameLength () / format.getFrameRate ());",
         "return (double) audioFileFormat.getFrameLength () / format.getFrameRate ();"),
        ("beatsAndTime.destinationIsBeats = true;\n\n        try\n",
         "beatsAndTime.destinationIsBeats = false;\n\n        try\n"),
        ("                    final Clips clips = new Clips ();",
         "                    if (internalClip.content instanceof Audio)\n"
         "                    {\n"
         "                        clip.playStart = internalClip.playStart;\n"
         "                        clip.content = internalClip.content;\n"
         "                        return clip;\n"
         "                    }\n\n"
         "                    final Clips clips = new Clips ();"),
    ])
    replace(formats / "reaper/ReaperCreator.java", [
        ("if (this.arrangementOrScenesGroup.getToggles ().get (0).isSelected ())",
         "if (this.arrangementOrScenesGroup == null || this.arrangementOrScenesGroup.getToggles ().get (0).isSelected ())"),
        ('final String value = parameters.destinationIsBeats ? "1" : "0";', 'final String value = "0";'),
        ('ReaperTags.ITEM_FADEIN, "1", fadeIn.toString ()', 'ReaperTags.ITEM_FADEIN, "0", fadeIn.toString ()'),
        ('ReaperTags.ITEM_FADEOUT, "1", fadeOut.toString ()', 'ReaperTags.ITEM_FADEOUT, "0", fadeOut.toString ()'),
    ])
    replace(formats / "dawproject/DawProjectCreator.java", [
        ("if (this.replaceArrangement.isSelected ())",
         "if (this.replaceArrangement != null && this.replaceArrangement.isSelected ())"),
    ])


def build(cache, output):
    if sys.platform != "win32":
        raise ValueError("This setup installs the Windows x64 converter")
    if output.exists() or not output.parent.is_dir():
        raise ValueError("Choose an unused output directory with an existing parent")
    cache.mkdir(parents=True, exist_ok=True)
    download = archive(cache, "projectconverter.zip", SOURCE)
    java = toolchain(cache, "jdk.zip", JDK, "jdk-25.0.5.1+2", "bin/java.exe")
    maven = toolchain(cache, "maven.zip", MAVEN, "apache-maven-3.9.11", "bin/mvn.cmd").parent.parent
    bootstrap = next((maven / "boot").glob("plexus-classworlds-*.jar"))
    with TemporaryDirectory(prefix="gaw-projectconverter-", dir=output.parent) as folder:
        work = Path(folder)
        with ZipFile(download) as package:
            package.extractall(work)
        source = work / f"ProjectConverter-{COMMIT}"
        patch(source)
        config = {**os.environ, "JAVA_HOME": str(java.parent.parent)}
        subprocess.run([java, "-classpath", bootstrap, f"-Dclassworlds.conf={maven / 'bin/m2.conf'}",
                        f"-Dmaven.home={maven}", f"-Dmaven.multiModuleProjectDirectory={source}",
                        "org.codehaus.plexus.classworlds.launcher.Launcher", "-B", "-ntp",
                        f"-Dmaven.repo.local={cache / 'm2'}", "-DskipTests", "package"],
                       cwd=source, env=config, check=True, timeout=480,
                       creationflags=subprocess.BELOW_NORMAL_PRIORITY_CLASS)
        lib = source / "target/lib"
        subprocess.run([java.with_name("javac.exe"), "-classpath", str(lib / "*"), "-d", lib,
                        TOOLS / "projectconverter/GawProjectConverter.java"], check=True, timeout=30)
        shutil.copyfile(source / "LICENSE", lib / "ProjectConverter-LICENSE")
        shutil.copyfile(TOOLS / "projectconverter/NOTICE.txt", lib / "GAW-NOTICE.txt")
        (lib / "gaw-projectconverter.json").write_text(json.dumps({"commit": COMMIT, "java": str(java)}),
                                                     encoding="utf-8")
        lib.rename(output)
    return {"projectconverter_lib": str(output), "java": str(java), "version": "1.2.14", "commit": COMMIT}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, default=TOOLS.parent / "target/daw-upstream")
    parser.add_argument("--out-dir", type=Path, default=TOOLS.parent / "target/projectconverter")
    args = parser.parse_args()
    try:
        output = args.out_dir.resolve()
        if args.out_dir == parser.get_default("out_dir"):
            output.parent.mkdir(exist_ok=True)
        result = build(args.cache.resolve(), output)
        print(json.dumps(result))
    except (OSError, ValueError, StopIteration, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
