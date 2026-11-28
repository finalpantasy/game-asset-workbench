"""Serve Game Asset Workbench tools over MCP stdio for one local project."""

import argparse
import json
import math
import os
import shutil
import signal
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path


SCRIPTS = Path(__file__).resolve().parent
VERSIONS = {"2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"}
WRITES = {"new_file", "new_dir"}
FILE_KINDS = {"file", "dir", *WRITES}


@dataclass(frozen=True)
class Field:
    name: str
    kind: str
    flag: str = ""
    optional: bool = False

    def schema(self):
        kind = {"bool": "boolean", "int": "integer", "number": "number"}.get(self.kind, "string")
        schema = {"type": kind}
        if self.kind == "int":
            schema["minimum"] = 0
        if self.kind in FILE_KINDS:
            schema["description"] = "Path relative to the server's project folder"
        return schema


@dataclass(frozen=True)
class Tool:
    description: str
    backend: str
    command: tuple
    fields: tuple
    statuses: tuple = (0,)
    json_output: bool = True

    def describe(self, name):
        return {
            "name": name,
            "description": self.description,
            "inputSchema": {
                "type": "object", "additionalProperties": False,
                "properties": {item.name: item.schema() for item in self.fields},
                "required": [item.name for item in self.fields if not item.optional],
            },
            "annotations": {
                "readOnlyHint": all(item.kind not in WRITES for item in self.fields),
                "destructiveHint": False,
            },
        }


LOOP = (
    Field("start", "int", "--start", True), Field("end", "int", "--end", True),
    Field("tags", "bool", "--tags", True), Field("end_inclusive", "bool", "--end-inclusive", True),
    Field("preview", "new_file", "--preview", True),
)
CLIP = (
    Field("clip", "text", "--clip", True), Field("clip_index", "int", "--clip-index", True),
)
TOOLS = {
    "gaw_texture_mask_check": Tool("Check a painted PNG against its Mark & Fix mask.", "gaw",
                                   ("textures", "check", "--json"), (
        Field("before", "file"), Field("after", "file"), Field("mask", "file", "--mask"),
        Field("allow_alpha", "bool", "--allow-alpha", True),
        Field("require_change", "bool", "--require-change", True),
    ), (0, 2)),
    "gaw_texture_usage": Tool("List textures and the GLB material slots using them.", "gaw",
                              ("textures", "--usage", "--json"), (Field("model", "file"),)),
    "gaw_extract_texture": Tool("Extract one embedded texture to a new file.", "gaw",
                                ("textures", "--json"), (
        Field("model", "file"), Field("image_index", "int", "--extract"), Field("output", "new_file", "--out"),
    )),
    "gaw_swap_texture": Tool("Replace one texture and save a verified new GLB.", "gaw", ("swap", "--json"), (
        Field("model", "file"), Field("image_index", "int", "--image-index"),
        Field("png", "file", "--png"), Field("output", "new_file", "--out"),
    )),
    "gaw_compare": Tool("Compare the textures, geometry, rig, weights, and clips in two GLBs.", "gaw",
                        ("compare", "--json"), (
        Field("before", "file"), Field("after", "file"),
        Field("tolerance", "int", "--tol", True), Field("fail_on", "text", "--fail-on", True),
    ), (0, 2)),
    "gaw_compare_tree": Tool("Compare the GLBs in two project folders.", "gaw",
                             ("compare-tree", "--json"), (
        Field("before", "dir"), Field("after", "dir"),
        Field("fail_on", "text", "--fail-on", True),
    ), (0, 2)),
    "gaw_inventory": Tool("List GLBs and basic asset information under a project folder.", "gaw",
                          ("inventory", "--json"), (Field("folder", "dir"),)),
    "gaw_report": Tool("Inspect the geometry and texture metadata of a GLB.", "gaw",
                       ("report", "--json"), (Field("model", "file"),)),
    "gaw_uv": Tool("Inspect a GLB's UV layout and optional named part.", "gaw", ("uv", "--json"), (
        Field("model", "file"), Field("part", "text", "--part", True),
    )),
    "gaw_clips": Tool("List animation clips and keyframes in a GLB.", "gaw", ("clips", "--json"), (
        Field("model", "file"), *CLIP,
    )),
    "gaw_sprite_sheet": Tool("Render a clip into a new sprite sheet. Supply a clip name or index.", "gaw",
                             ("sprite-sheet", "--json"), (
        Field("model", "file"), *CLIP, Field("output", "new_file", "--out"),
        Field("frames", "int", "--frames", True), Field("columns", "int", "--columns", True),
        Field("size", "int", "--size", True),
    )),
    "gaw_sprite_frames": Tool("Build a Godot SpriteFrames resource from a sprite-sheet manifest.", "gaw",
                               ("sprite-frames", "--json"), (
        Field("manifest", "file"), Field("output", "new_file", "--out"),
    )),
    "gaw_render": Tool("Save a still image of a GLB without opening the viewer.", "gaw", ("render",), (
        Field("model", "file"), Field("output", "new_file", "--out"),
        Field("yaw", "number", "--yaw", True), Field("size", "int", "--size", True),
        Field("model_only", "bool", "--model-only", True), *CLIP,
    ), json_output=False),
    "gaw_request": Tool("Read a saved Mark & Fix request JSON.", "gaw", ("requests", "show", "--json"), (
        Field("request", "file"),
    )),
    "gaw_ffix_search": Tool("Find fields in a local FFIX reference library.", "gaw",
                            ("ffix", "search", "--json"), (
        Field("query", "text", optional=True),
        Field("actor", "text", "--actor", True), Field("limit", "int", "--limit", True),
    )),
    "gaw_ffix_field": Tool("Inspect a field in a local FFIX reference library.", "gaw",
                           ("ffix", "field", "--json"), (
        Field("id", "text"),
    )),
    "gaw_ffix_model": Tool("Find a model and its reference sheet in a local FFIX library.", "gaw",
                            ("ffix", "model", "--json"), (
        Field("key", "text"),
        Field("kind", "text", "--kind", True),
    )),
    "gaw_deform": Tool("Measure animation-induced mesh folds and pinches in two GLBs.", "gaw",
                       ("deform", "--json"), (
        Field("before", "file"), Field("after", "file"),
        Field("clips", "text", "--clips", True), Field("steps", "int", "--steps", True),
    )),
    "gaw_pattern": Tool("Write a sewing-pattern UV layout into a new project folder.", "gaw",
                        ("pattern", "--json"), (
        Field("model", "file"), Field("output", "new_dir", "--out-dir"),
        Field("size", "int", "--size", True),
    )),
    "gaw_audio_loop": Tool("Check or discover music loop points and optionally write a seam preview.", "audio",
                           ("loop",), (
        Field("audio", "file"), *LOOP, Field("candidates", "int", "--candidates", True),
    )),
    "gaw_audio_rank": Tool("Rank renders for listening review using local orchestra references.", "audio",
                           ("rank",), (Field("reference", "dir"), Field("renders", "dir"))),
    "gaw_audio_profile": Tool("Profile the source codec and bandwidth for a restoration trial.", "remaster",
                              ("profile",), (
        Field("audio", "file"), Field("known_clean", "bool", "--known-clean", True),
    )),
    "gaw_audio_restore_check": Tool("Compare restoration timing and map the original loop.", "remaster",
                                    ("compare",), (
        Field("source", "file"), Field("candidate", "file"), *LOOP,
    ), (0, 2)),
    "gaw_face_fit_setup": Tool("Create editable facial controls in a new Blender file.", "blender", ("setup",), (
        Field("scene", "file"), Field("output", "new_file"), Field("object", "text", "--object"),
        Field("config", "file", "--config"),
    )),
    "gaw_face_fit": Tool("Fit Blender landmark controls and save a new scene with the shape key.", "blender", ("fit",), (
        Field("scene", "file"), Field("output", "new_file"), Field("object", "text", "--object"),
        Field("targets", "file", "--targets", True),
    )),
}


def executable(name):
    path = shutil.which(name)
    if path is None:
        raise ValueError(f"Executable not found: {name}")
    return str(Path(path).resolve())


def relative_path(value, kind, root):
    if not isinstance(value, str) or not value:
        raise ValueError("Pass a nonempty project-relative path")
    path = Path(value)
    if path.anchor or ".." in path.parts:
        raise ValueError("Use paths inside the project folder")
    local = root / path
    resolved = local.resolve()
    if not resolved.is_relative_to(root):
        raise ValueError("Path resolves outside the project folder")
    if kind == "dir" and not resolved.is_dir():
        raise ValueError("Directory does not exist")
    if kind == "file" and not resolved.is_file():
        raise ValueError("File does not exist")
    if kind in WRITES and (local.is_symlink() or resolved.exists() or not resolved.parent.is_dir()):
        raise ValueError("Output must be a new path in an existing project directory")
    return str(resolved)


def argv_values(tool, args, root):
    permitted = {item.name for item in tool.fields}
    if not isinstance(args, dict) or args.keys() - permitted:
        raise ValueError("Pass only arguments listed for this tool")
    argv, outputs = [], {}
    for item in tool.fields:
        if item.name not in args:
            if item.optional:
                continue
            raise ValueError(f"Missing required argument: {item.name}")
        value = args[item.name]
        if item.kind == "bool":
            if type(value) is not bool:
                raise ValueError(f"{item.name} must be boolean")
            if value:
                argv.append(item.flag)
            continue
        if item.kind in FILE_KINDS:
            value = relative_path(value, item.kind, root)
            if item.kind in WRITES:
                outputs[item.name] = value
        elif item.kind == "int":
            if type(value) is not int or value < 0:
                raise ValueError(f"{item.name} must be a nonnegative integer")
        elif item.kind == "number":
            if type(value) not in (int, float) or not math.isfinite(value):
                raise ValueError(f"{item.name} must be a finite number")
        elif not isinstance(value, str) or not value or value.startswith("-"):
            raise ValueError(f"{item.name} must be text")
        if item.flag:
            argv.append(item.flag)
        argv.append(str(value))
    return argv, outputs


def run(argv, root):
    interrupt = {"creationflags": subprocess.BELOW_NORMAL_PRIORITY_CLASS} if os.name == "nt" else {"start_new_session": True}
    with subprocess.Popen(argv, cwd=root, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, encoding="utf-8", errors="replace", **interrupt) as child:
        try:
            stdout, stderr = child.communicate(timeout=600)
        except subprocess.TimeoutExpired:
            if os.name == "nt":
                subprocess.run(["taskkill", "/PID", str(child.pid), "/T", "/F"], capture_output=True)
            else:
                os.killpg(child.pid, signal.SIGKILL)
            child.kill()
            child.communicate()
            raise ValueError("The tool exceeded its ten-minute execution limit") from None
        return child.returncode, stdout, stderr


def output_report(stdout, mode, json_output):
    if not json_output:
        return stdout.strip()
    text = stdout.strip()
    if mode == "blender":
        for line in reversed(text.splitlines()):
            if line.startswith("{"):
                text = line
                break
    try:
        return json.loads(text)
    except ValueError as exc:
        raise ValueError("The tool did not return a JSON report") from exc


def call(name, arguments, config):
    tool = TOOLS.get(name) if isinstance(name, str) else None
    if tool is None:
        raise ValueError(f"Unknown tool: {name}")
    argv, outputs = argv_values(tool, arguments, config.root)
    if name == "gaw_request":
        request_file = Path(argv[0])
        if request_file.name != "request.json":
            raise ValueError("Select the exported request.json")
        argv[0] = str(request_file.parent)
    if tool.backend == "gaw":
        backend = [executable(config.gaw), "--project", str(config.root)]
        if tool.command[0] == "ffix":
            if config.ffix_library is None:
                raise ValueError("Set --ffix-library when starting the server")
            argv.extend(["--library", str(config.ffix_library)])
    elif tool.backend == "blender":
        backend = [executable(config.blender), "-b", "--disable-autoexec", "--python-exit-code", "1",
                   "--python", str(SCRIPTS / "face_fit.py"), "--"]
    else:
        script = "audio_review.py" if tool.backend == "audio" else "audio_remaster.py"
        backend = [sys.executable, "-B", str(SCRIPTS / script)]
        if name == "gaw_audio_loop":
            argv.extend(["--pymusiclooper", config.pymusiclooper])
        if name == "gaw_audio_rank":
            for folder in argv[:2]:
                if any(not path.resolve().is_relative_to(config.root) for path in Path(folder).iterdir()):
                    raise ValueError("An audio folder contains a path outside the project")
            argv.extend(["--fadtk", config.fadtk])
    status, out, err = run([*backend, *tool.command, *argv], config.root)
    if status not in tool.statuses:
        raise ValueError((err.strip() or out.strip() or f"Tool exited with code {status}")[-2200:])
    if name == "gaw_pattern":
        report = json.loads((Path(outputs["output"]) / "checks.json").read_text(encoding="utf-8"))
    else:
        report = output_report(out, tool.backend, tool.json_output)
    result = {"exit_code": status, "report": report}
    if outputs:
        result["outputs"] = outputs
    return {"content": [{"type": "text", "text": json.dumps(result)}], "structuredContent": result}


def reply(request, config):
    method, params = request.get("method"), request.get("params", {})
    if method == "initialize":
        version = params.get("protocolVersion")
        return {"protocolVersion": version if version in VERSIONS else "2025-11-25",
                "capabilities": {"tools": {}}, "serverInfo": {"name": "gaw", "version": "0.1.0"}}
    if method == "ping":
        return {}
    if method == "tools/list":
        return {"tools": [tool.describe(name) for name, tool in TOOLS.items()]}
    if method == "tools/call":
        try:
            return call(params.get("name"), params.get("arguments", {}), config)
        except (ValueError, OSError, RuntimeError) as exc:
            return {"isError": True, "content": [{"type": "text", "text": str(exc)}]}
    raise LookupError("Method not found")


def serve(config):
    for line in sys.stdin:
        ident = None
        try:
            request = json.loads(line)
            if not isinstance(request, dict):
                raise TypeError("Expected an object")
            if "id" not in request:
                continue
            ident = request["id"]
            response = {"result": reply(request, config)}
        except (json.JSONDecodeError, OverflowError):
            response = {"error": {"code": -32700, "message": "Parse error"}}
        except (TypeError, AttributeError):
            response = {"error": {"code": -32600, "message": "Invalid request"}}
        except LookupError:
            response = {"error": {"code": -32601, "message": "Method not found"}}
        print(json.dumps({"jsonrpc": "2.0", "id": ident, **response}), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    packaged = SCRIPTS.parent / ("gaw.exe" if os.name == "nt" else "gaw")
    parser.add_argument("--gaw", default=str(packaged) if packaged.is_file() else "gaw")
    parser.add_argument("--ffix-library", type=Path, help="Trusted FFIX reference library with its query helper")
    parser.add_argument("--blender", default="blender")
    parser.add_argument("--pymusiclooper", default="pymusiclooper")
    parser.add_argument("--fadtk", default="fadtk")
    args = parser.parse_args()
    args.root = args.root.resolve()
    if not args.root.is_dir():
        parser.error("--root needs an existing project directory")
    if args.ffix_library is not None:
        args.ffix_library = args.ffix_library.resolve()
        if not (args.ffix_library / "index/query.py").is_file():
            parser.error("--ffix-library must contain index/query.py")
    for parent in (args.root, *args.root.parents):
        if ((parent / "FF9.exe").is_file() or (parent / "x64/FF9.exe").is_file()) and not args.root.is_relative_to(parent / "Modding"):
            parser.error("Choose a project under Modding or outside the installed game")
    sys.stdin.reconfigure(encoding="utf-8")
    serve(args)


if __name__ == "__main__":
    main()
