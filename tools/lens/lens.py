"""GAW lens: token-budgeted digests of game assets. `py -3.14 -B lens.py help` lists commands.

Each command lives in lens_<cmd>.py next to this file and is found automatically.
"""
from __future__ import annotations

import argparse
import importlib
import json
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from lens_core import LensError, Report, prepare_out_dir  # noqa: E402


def commands() -> dict[str, object]:
    out = {}
    for p in sorted(HERE.glob("lens_*.py")):
        name = p.stem[5:]
        if name in ("core",) or name.startswith("_") or name.endswith("_bpy"):   # *_bpy run inside Blender
            continue
        try:
            out[name] = importlib.import_module(p.stem)
        except Exception as e:  # noqa: BLE001
            out[name] = e
    return out


def main(argv: list[str] | None = None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    cmds = commands()
    if not argv or argv[0] in ("help", "-h", "--help"):
        print("lens <command> [args] [--out-dir NEW] [--budget N] [--json] [--fail-on warn|error]")
        for n, m in cmds.items():
            h = getattr(m, "HELP", f"(failed to import: {m})")
            print(f"  {n:10s} {h}")
        print("`lens <command> -h` for its flags. Full detail lands in --out-dir/report.json.")
        return 0
    name = argv.pop(0)
    mod = cmds.get(name)
    if mod is None:
        print(f"lens: unknown command {name!r}; run `lens help`", file=sys.stderr)
        return 2
    if isinstance(mod, Exception):
        print(f"lens: command {name} failed to import: {mod}", file=sys.stderr)
        return 2
    p = argparse.ArgumentParser(prog=f"lens {name}", description=mod.HELP)
    mod.add_args(p)
    p.add_argument("--out-dir", help="new or empty folder for report.json and images")
    p.add_argument("--budget", type=int, default=getattr(mod, "DEFAULT_BUDGET", 40), help="max stdout lines (default 40)")
    p.add_argument("--json", action="store_true", help="print compact JSON (headline, counts, top findings) instead of text")
    p.add_argument("--fail-on", choices=["warn", "error"], help="exit 1 when a finding at this level or worse exists")
    args = p.parse_args(argv)
    t0 = time.time()
    try:
        rep = Report(name, prepare_out_dir(args.out_dir), args.budget)
        mod.run(args, rep)
    except LensError as e:
        print(f"lens {name}: {e}", file=sys.stderr)
        return 2
    rep.data.setdefault("seconds", round(time.time() - t0, 2))
    rep.write()
    if args.json:
        j = rep.to_json()
        j["findings"] = j["findings"][: max(args.budget - 3, 0)]
        j.pop("data", None)
        print(json.dumps(j, separators=(",", ":"), default=str))
    else:
        print(rep.render_text())
    c = rep.counts()
    if args.fail_on == "error" and c["error"]:
        return 1
    if args.fail_on == "warn" and (c["error"] or c["warn"]):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
