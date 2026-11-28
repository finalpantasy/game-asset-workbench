"""Build a redistributable without embedding the builder's home-directory paths."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import time

parser = argparse.ArgumentParser()
parser.add_argument("--target-dir", type=Path)
parser.add_argument("--jobs", type=int, default=2)
args = parser.parse_args()
if args.jobs < 1:
    parser.error("--jobs must be positive")
root = Path(__file__).resolve().parents[1]
target = (args.target_dir or root / "target/redistributable").resolve()
home = Path.home()
maps = []
for path, replacement in [(home, "/builder"), (root, "/gaw")]:
    for source in {str(path), path.as_posix()}:
        maps.append(f"--remap-path-prefix={source}={replacement}")
env = os.environ.copy()
env.pop("RUSTFLAGS", None)
env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(sorted(maps))
env["CARGO_TARGET_DIR"] = str(target)
flags = subprocess.BELOW_NORMAL_PRIORITY_CLASS | subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
command = ["cargo", "build", "--release", "--locked", "--offline", "--bins", "--jobs", str(args.jobs)]
started = time.monotonic()
child = subprocess.Popen(command, cwd=root, env=env, creationflags=flags, stdout=sys.stdout, stderr=sys.stderr)
print(f"Building redistributable; owned PID {child.pid}; path remapping enabled; 600-second lease", flush=True)
try:
    code = child.wait(timeout=600)
except subprocess.TimeoutExpired:
    if os.name == "nt":
        subprocess.run(["taskkill", "/PID", str(child.pid), "/T", "/F"], capture_output=True)
    else:
        child.kill()
    child.wait()
    print("Build lease expired. Rerun to reuse completed dependency artifacts.", flush=True)
    raise SystemExit(124)
print(f"Build exited {code} after {time.monotonic() - started:.1f} seconds", flush=True)
raise SystemExit(code)
