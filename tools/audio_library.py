"""Sync local audio libraries and arrange their assets in Music Workshop."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path, PurePosixPath
import re
import secrets
import shutil
from subprocess import TimeoutExpired
import sys
from tempfile import NamedTemporaryFile, TemporaryDirectory
from threading import Lock
from urllib.parse import parse_qs, urlsplit

from audio_mix import MAX_TRACKS, normalize_session, render, scoped_stem, wav_layout
from audio_session import inspect as inspect_session, load as load_session, validate_known


HERE = Path(__file__).resolve().parent
FORMATS = {
    ".wav": "audio/wav", ".flac": "audio/flac", ".mp3": "audio/mpeg",
    ".ogg": "audio/ogg", ".opus": "audio/ogg", ".aif": "audio/aiff", ".aiff": "audio/aiff",
}
KEY = re.compile(r"[a-z][a-z0-9-]{0,39}")
FOLDER = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}")
ASSET = re.compile(r"[a-f0-9]{32}")
MAX_ROWS = 100000
MAX_COPY = 4 * 1024**3


def read_json(path, limit=64 * 1024**2):
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    if len(data) > limit:
        raise ValueError(f"{path.name} exceeds its size limit")
    return json.loads(data)


def save_json(path, data):
    payload = json.dumps(data, indent=2, ensure_ascii=False, allow_nan=False) + "\n"
    path.write_text(payload, encoding="utf-8")


def update_json(path, data):
    if path.is_symlink():
        raise ValueError("Use a regular library configuration file")
    with NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as staging:
        pending = Path(staging.name)
        try:
            json.dump(data, staging, ensure_ascii=False, indent=2, allow_nan=False)
            staging.write("\n")
            staging.close()
            pending.replace(path)
        finally:
            pending.unlink(missing_ok=True)


def configuration(path, missing=False):
    if missing and not path.exists():
        return {"schema_version": 1, "libraries": []}
    data = read_json(path, 1024**2)
    if not isinstance(data, dict) or data.get("schema_version") != 1 or not isinstance(data.get("libraries"), list):
        raise ValueError("Use a version 1 audio library registry")
    seen = set()
    for spec in data["libraries"]:
        if not isinstance(spec, dict) or not isinstance(spec.get("id"), str) or not KEY.fullmatch(spec["id"]):
            raise ValueError("Library IDs use lowercase letters, digits, and hyphens")
        if (spec["id"] in seen or not isinstance(spec.get("label"), str) or not 1 <= len(spec["label"]) <= 80
            or not isinstance(spec.get("root"), str) or not Path(spec["root"]).is_absolute()):
            raise ValueError("Libraries need distinct IDs, labels, and absolute folders")
        seen.add(spec["id"])
    return data


@contextmanager
def edit_registry(path):
    with path.with_name(path.name + ".lock").open("a+b") as guard:
        if os.name == "nt":
            import msvcrt
            guard.seek(0)
            msvcrt.locking(guard.fileno(), msvcrt.LK_LOCK, 1)
        else:
            import fcntl
            fcntl.flock(guard.fileno(), fcntl.LOCK_EX)
        yield


def register(path, key, label, directory):
    if (not isinstance(key, str) or not KEY.fullmatch(key) or not isinstance(label, str) or
        not 1 <= len(label.strip()) <= 80 or not str(directory).strip()):
        raise ValueError("Provide an existing folder, a label, and a lowercase library ID")
    directory = Path(directory).resolve(strict=True)
    if not directory.is_dir():
        raise ValueError("Register an existing audio directory")
    with edit_registry(path):
        config = configuration(path, missing=True)
        for spec in config["libraries"]:
            existing = Path(spec["root"]).resolve()
            if spec["id"] == key or directory.is_relative_to(existing) or existing.is_relative_to(directory):
                raise ValueError("The library ID or folder is already registered")
        config["libraries"].append({"id": key, "label": label.strip(), "root": str(directory)})
        update_json(path, config)
    return {"id": key, "label": label.strip()}


def asset_id(library, relative):
    return hashlib.sha256((library + "\0" + relative).encode("utf-8")).hexdigest()[:32]


def paths(root):
    # Directory aliases can leave a registered root on Windows and Unix.
    for directory, folders, files in os.walk(root, followlinks=False):
        where = Path(directory)
        folders[:] = sorted(name for name in folders if not (
            (where / name).is_symlink() or (where / name).is_junction()))
        for name in sorted(files):
            path = where / name
            if path.suffix.lower() in FORMATS and not path.is_symlink() and path.is_file():
                yield path


def scan(config, previous=None):
    old = {row["id"]: row for row in previous["assets"]} if previous else {}
    libraries, assets = [], []
    added = updated = skipped = 0
    for spec in config["libraries"]:
        key = spec["id"]
        root = Path(spec["root"]).resolve()
        online = root.is_dir()
        start_count = len(assets)
        if online:
            for path in paths(root):
                if len(assets) >= MAX_ROWS:
                    raise ValueError(f"Limit the catalog to {MAX_ROWS} audio files")
                relative = path.relative_to(root).as_posix()
                identifier = asset_id(key, relative)
                try:
                    stamp = path.stat()
                    if not stamp.st_size:
                        continue
                    prior = old.get(identifier)
                    if prior and (prior["size"], prior["mtime_ns"]) == (stamp.st_size, stamp.st_mtime_ns):
                        assets.append(prior)
                        continue
                    info = wav_layout(path) if path.suffix.lower() == ".wav" else None
                except (OSError, ValueError):
                    skipped += 1
                    continue
                assets.append({"id": identifier, "library": key, "path": relative, "size": stamp.st_size,
                               "mtime_ns": stamp.st_mtime_ns, "seconds": info[2] / info[0] if info and info[0] else None,
                               "rate": info[0] if info else None, "channels": info[1] if info else None})
                added += prior is None
                updated += prior is not None
        else:
            assets.extend(row for row in old.values() if row["library"] == key)
        libraries.append({"id": key, "label": spec["label"], "online": online, "assets": len(assets) - start_count})
    current = {row["id"] for row in assets}
    report = {"libraries": libraries, "assets": len(assets), "added": added, "changed": updated,
              "removed": len(old.keys() - current), "skipped": skipped}
    return {"schema_version": 1, "synced": datetime.now(timezone.utc).isoformat(), "libraries": libraries,
            "report": report, "assets": assets}


def read_catalog(path):
    catalog = read_json(path)
    if (not isinstance(catalog, dict) or catalog.get("schema_version") != 1 or
        not isinstance(catalog.get("assets"), list) or len(catalog["assets"]) > MAX_ROWS):
        raise ValueError("Use a version 1 audio catalog from sync")
    ids = set()
    for row in catalog["assets"]:
        if not isinstance(row, dict) or not {"id", "library", "path", "size", "mtime_ns"} <= row.keys():
            raise ValueError("Invalid audio catalog row")
        identifier, key, relative = row["id"], row["library"], row["path"]
        if not all(isinstance(value, str) for value in (identifier, key, relative)):
            raise ValueError("Invalid audio catalog identity")
        path = PurePosixPath(relative)
        if (not KEY.fullmatch(key) or path.is_absolute() or "\\" in relative or ":" in relative or
            ".." in path.parts or path.suffix.lower() not in FORMATS or identifier != asset_id(key, relative)
            or identifier in ids or type(row["size"]) is not int or not 0 < row["size"]
            or type(row["mtime_ns"]) is not int):
            raise ValueError("Invalid audio catalog path or identity")
        ids.add(identifier)
    return catalog


def search(catalog, text="", key="", limit=100, offset=0):
    if not 1 <= limit <= 500 or not 0 <= offset <= MAX_ROWS or len(text) > 256:
        raise ValueError("Use up to 500 results per page and 256 characters of search text")
    terms = text.casefold().split()
    labels = {row["id"]: row["label"] for row in catalog["libraries"]}
    matches = []
    for row in catalog["assets"]:
        if key and row["library"] != key:
            continue
        target = (row["path"] + " " + labels.get(row["library"], "")).casefold()
        if all(term in target for term in terms):
            matches.append(row)
    return {"total": len(matches), "offset": offset, "results": matches[offset:offset + limit],
            "libraries": catalog["libraries"]}


def accessible(config, row):
    directory = next((spec["root"] for spec in config["libraries"] if spec["id"] == row["library"]), None)
    if directory is None:
        raise ValueError("The asset belongs to a library outside the active registry")
    root = Path(directory).resolve(strict=True)
    path = (root / row["path"]).resolve(strict=True)
    if not path.is_relative_to(root) or path.suffix.lower() not in FORMATS or not path.is_file():
        raise ValueError("The asset is outside its registered library")
    stamp = path.stat()
    if (stamp.st_size, stamp.st_mtime_ns) != (row["size"], row["mtime_ns"]):
        raise ValueError("Audio changed on disk. Sync the library and try again.")
    return path


def requested_rows(catalog, layout, root):
    if not isinstance(layout, dict) or layout.keys() - {"clips", "master", "loop", "sample_rate"}:
        raise ValueError("Use a layout with clips plus optional sample_rate, master, and loop")
    clips = layout.get("clips")
    if not isinstance(clips, list) or not 1 <= len(clips) <= MAX_TRACKS:
        raise ValueError(f"Use between 1 and {MAX_TRACKS} clips")
    rows = {row["id"]: row for row in catalog["assets"]}
    selected = []
    for clip in clips:
        if not isinstance(clip, dict) or ("id" in clip) == ("file" in clip):
            raise ValueError("Each clip needs a catalog ID or a project-relative source file")
        if "id" in clip:
            if not isinstance(clip["id"], str) or clip["id"] not in rows:
                raise ValueError("Select audio IDs from the current catalog")
            selected.append((clip, rows[clip["id"]]))
        else:
            path = scoped_stem(clip["file"], root)
            selected.append(({**clip, "file": path.relative_to(root).as_posix()}, None))
    return selected


def arrange(config, catalog, layout, root, output):
    if output.exists() or not output.is_relative_to(root) or not output.parent.is_dir():
        raise ValueError("Choose a new output folder inside the audio project")
    selected = requested_rows(catalog, layout, root)
    unique = {row["id"]: row for _, row in selected if row is not None}
    if sum(row["size"] for row in unique.values()) > MAX_COPY:
        raise ValueError("The selected files exceed the 4 GiB import budget")
    with TemporaryDirectory(prefix="gaw-library-", dir=output.parent) as working:
        stage = Path(working)
        if unique:
            (stage / "stems").mkdir()
        files = {}
        for index, row in enumerate(unique.values(), 1):
            source = accessible(config, row)
            name = re.sub(r"[^A-Za-z0-9_-]+", "-", source.stem).strip("-")[:48] or "audio"
            file = "stems/" + f"{index:02d}-{name}" + source.suffix.lower()
            shutil.copyfile(source, stage / file)
            accessible(config, row)
            files[row["id"]] = file
        tracks = [clip if row is None else
                  {**{k: v for k, v in clip.items() if k != "id"},
                   "file": (stage.relative_to(root) / files[row["id"]]).as_posix()} for clip, row in selected]
        spec = {"schema_version": 1, "tracks": tracks,
                **{k: v for k, v in layout.items() if k != "clips"}}
        session, sources = normalize_session(spec, root)
        validate_known(session, sources)
        prefix = output.relative_to(root)
        for track, source in zip(session["tracks"], sources):
            if source.is_relative_to(stage):
                track["file"] = (prefix / source.relative_to(stage)).as_posix()
        report = {"clips": len(tracks), "copies": len(files), "sample_rate": session["sample_rate"],
                  "reused": len({clip["file"] for clip, row in selected if row is None}),
                  "sources": [{"id": row["id"], "library": row["library"], "path": row["path"], "copy": files[row["id"]]}
                              for row in unique.values()]}
        save_json(stage / "mix-session.json", session)
        save_json(stage / "import-report.json", report)
        stage.rename(output)
    return report


def revision_path(root, name):
    if not FOLDER.fullmatch(name):
        raise ValueError("Select a saved session")
    expected = root / "sessions" / name / "mix-session.json"
    resolved = expected.resolve(strict=True)
    if resolved != expected or not resolved.is_file():
        raise ValueError("Select a regular saved session")
    return resolved


def revisions(root):
    parent = root / "sessions"
    if not parent.is_dir():
        return []
    if parent.resolve() != parent:
        raise ValueError("Use a regular sessions folder")
    results = []
    for path in parent.iterdir():
        if FOLDER.fullmatch(path.name) and path.is_dir():
            try:
                file = revision_path(root, path.name)
                modified = file.stat().st_mtime_ns
            except (OSError, ValueError):
                continue
            results.append((modified, path.name))
    return [name for _, name in sorted(results, reverse=True)[:200]]


class Studio(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, args):
        self.config_path = args.config.resolve()
        self.catalog_path = args.catalog.resolve()
        self.root = args.project_root.resolve(strict=True)
        self.catalog = read_catalog(self.catalog_path) if self.catalog_path.exists() else scan(configuration(self.config_path))
        self.token = secrets.token_urlsafe(24)
        self.modify = Lock()
        super().__init__(("127.0.0.1", args.port), Browser)

    def library(self):
        return configuration(self.config_path)


class Browser(BaseHTTPRequestHandler):
    def log_message(self, *_):
        return

    def send(self, status, data, content_type="application/json; charset=utf-8"):
        payload = data if isinstance(data, bytes) else json.dumps(data, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(payload)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(payload)

    def route(self):
        port = self.server.server_port
        resource = urlsplit(self.path)
        prefix = "/" + self.server.token + "/"
        if self.headers.get("Host") != f"127.0.0.1:{port}" or not resource.path.startswith(prefix):
            self.send(HTTPStatus.NOT_FOUND, {"error": "Studio URL not found"})
            return None, {}
        return resource.path[len(prefix):], parse_qs(resource.query)

    def stream(self, path, size, mime):
        start, end, status = 0, size - 1, HTTPStatus.OK
        if header := self.headers.get("Range"):
            match = re.fullmatch(r"bytes=(\d*)-(\d*)", header)
            if not match or not (match[1] or match[2]):
                return self.send(HTTPStatus.REQUESTED_RANGE_NOT_SATISFIABLE, {"error": "Use one byte range"})
            if match[1]:
                start = int(match[1])
                end = min(end, int(match[2])) if match[2] else end
            else:
                start = max(0, size - int(match[2]))
            if not 0 <= start <= end < size:
                return self.send(HTTPStatus.REQUESTED_RANGE_NOT_SATISFIABLE, {"error": "Byte range unavailable"})
            status = HTTPStatus.PARTIAL_CONTENT
        with path.open("rb") as stream:
            stream.seek(start)
            self.send_response(status)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Cache-Control", "no-store")
            self.send_header("X-Content-Type-Options", "nosniff")
            if status == HTTPStatus.PARTIAL_CONTENT:
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            self.end_headers()
            if self.command == "HEAD":
                return
            remaining = end - start + 1
            while remaining:
                chunk = stream.read(min(remaining, 256 * 1024))
                if not chunk:
                    return
                self.wfile.write(chunk)
                remaining -= len(chunk)

    def do_GET(self):
        try:
            route, query = self.route()
            if route is None:
                return
            if route == "":
                return self.send(HTTPStatus.OK, (HERE / "audio_library.html").read_bytes(), "text/html; charset=utf-8")
            if route == "studio.js":
                return self.send(HTTPStatus.OK, (HERE / "audio_library_studio.js").read_bytes(),
                                 "text/javascript; charset=utf-8")
            if route == "wavesurfer.js":
                return self.send(HTTPStatus.OK, (HERE / "vendor/wavesurfer-8.1.1.min.js").read_bytes(),
                                 "text/javascript; charset=utf-8")
            if route == "catalog":
                params = {key: query.get(key, [""])[0] for key in ("q", "library", "offset")}
                return self.send(HTTPStatus.OK, search(self.server.catalog, params["q"], params["library"],
                                                       offset=int(params["offset"] or 0)))
            if route == "revisions":
                return self.send(HTTPStatus.OK, {"sessions": revisions(self.server.root)})
            if route == "open":
                root = self.server.root
                path = revision_path(root, query.get("name", [""])[0])
                return self.send(HTTPStatus.OK, inspect_session(path, root))
            saved_media = re.fullmatch(r"media/([a-zA-Z0-9][a-zA-Z0-9_-]{0,63})/([0-9]{1,2})", route)
            if saved_media:
                root = self.server.root
                _, sources = load_session(revision_path(root, saved_media[1]), root)
                index = int(saved_media[2])
                if index >= len(sources):
                    raise ValueError("Select a clip in the saved session")
                path = sources[index]
                return self.stream(path, path.stat().st_size, FORMATS[path.suffix.lower()])
            if route.startswith("audio/") and ASSET.fullmatch(route[6:]):
                row = next((item for item in self.server.catalog["assets"] if item["id"] == route[6:]), None)
                if row is None:
                    raise ValueError("Sync the library before opening this asset")
                path = accessible(self.server.library(), row)
                return self.stream(path, row["size"], FORMATS[path.suffix.lower()])
            match = re.fullmatch(r"session/([a-zA-Z0-9][a-zA-Z0-9_-]{0,63})/(studio\.html|premaster\.wav|master\.wav|loop-seam\.wav)", route)
            if match:
                base = self.server.root / "sessions" / match[1] / "bounce"
                path = (base / match[2]).resolve(strict=True)
                if not path.is_relative_to(self.server.root) or path.parent != base or not path.is_file():
                    raise ValueError("Bounce is outside the project")
                if path.suffix == ".html":
                    return self.send(HTTPStatus.OK, path.read_bytes(), "text/html; charset=utf-8")
                return self.stream(path, path.stat().st_size, "audio/wav")
            self.send(HTTPStatus.NOT_FOUND, {"error": "Studio route not found"})
        except (BrokenPipeError, ConnectionResetError):
            pass
        except (OSError, ValueError, KeyError, TypeError) as error:
            self.send(HTTPStatus.BAD_REQUEST, {"error": str(error)})

    do_HEAD = do_GET

    def do_POST(self):
        try:
            route, _ = self.route()
            if route is None:
                return
            if self.headers.get("Origin") != f"http://127.0.0.1:{self.server.server_port}":
                return self.send(HTTPStatus.FORBIDDEN, {"error": "Use the local Studio page"})
            count = int(self.headers.get("Content-Length", "0"))
            if not 0 < count <= 128 * 1024:
                raise ValueError("Studio request is empty or too large")
            data = json.loads(self.rfile.read(count))
            if not isinstance(data, dict):
                raise ValueError("Use a JSON object")
            if not self.server.modify.acquire(blocking=False):
                return self.send(HTTPStatus.CONFLICT, {"error": "Another sync or render is running"})
            try:
                if route == "add":
                    register(self.server.config_path, data["id"], data["label"], data["directory"])
                if route in ("sync", "add"):
                    catalog = scan(self.server.library(), self.server.catalog)
                    update_json(self.server.catalog_path, catalog)
                    self.server.catalog = catalog
                    return self.send(HTTPStatus.OK, catalog["report"])
                if route == "arrange":
                    name = data["name"]
                    if not isinstance(name, str) or not FOLDER.fullmatch(name):
                        raise ValueError("Session names use up to 64 letters, digits, underscores, or hyphens")
                    project = self.server.root / "sessions"
                    project.mkdir(exist_ok=True)
                    if project.resolve() != project:
                        raise ValueError("Use a regular sessions folder")
                    output = project / name
                    result = arrange(self.server.library(), self.server.catalog, data["layout"], self.server.root, output)
                    result["session"] = (output / "mix-session.json").relative_to(self.server.root).as_posix()
                    if data.get("bounce") is True:
                        args = argparse.Namespace(session=output / "mix-session.json", ffmpeg="ffmpeg", stem=None)
                        try:
                            render(args, self.server.root, output / "bounce")
                            result["studio"] = f"session/{name}/studio.html"
                        except (OSError, ValueError, TimeoutExpired) as error:
                            result["render_error"] = str(error)
                    return self.send(HTTPStatus.OK, result)
                self.send(HTTPStatus.NOT_FOUND, {"error": "Studio route not found"})
            finally:
                self.server.modify.release()
        except (BrokenPipeError, ConnectionResetError):
            pass
        except (OSError, ValueError, TypeError, KeyError, TimeoutExpired, RecursionError) as error:
            self.send(HTTPStatus.BAD_REQUEST, {"error": str(error)})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("add", "sync", "search", "arrange", "serve"):
        cmd = commands.add_parser(name)
        if name != "search":
            cmd.add_argument("--config", type=Path, required=True)
        if name in ("search", "arrange", "serve"):
            cmd.add_argument("--catalog", type=Path, required=True)
        if name in ("arrange", "serve"):
            cmd.add_argument("--project-root", type=Path, default=Path.cwd())
        if name in ("sync", "arrange"):
            cmd.add_argument("--out-dir", type=Path, required=True)
        if name == "add":
            cmd.add_argument("--id", required=True)
            cmd.add_argument("--label", required=True)
            cmd.add_argument("--directory", type=Path, required=True)
        if name == "sync":
            cmd.add_argument("--previous", type=Path)
        if name == "search":
            cmd.add_argument("--query", default="")
            cmd.add_argument("--library", default="")
            cmd.add_argument("--limit", type=int, default=100)
            cmd.add_argument("--offset", type=int, default=0)
        if name == "arrange":
            cmd.add_argument("--layout", type=Path, required=True)
        if name == "serve":
            cmd.add_argument("--port", type=int, default=0)
    args = parser.parse_args()
    try:
        if args.command == "serve":
            with Studio(args) as server:
                print(f"http://127.0.0.1:{server.server_port}/{server.token}/", flush=True)
                server.serve_forever()
            return 0
        if args.command == "add":
            result = register(args.config, args.id, args.label, args.directory)
        elif args.command == "sync":
            previous = read_catalog(args.previous) if args.previous else None
            catalog = scan(configuration(args.config), previous)
            args.out_dir.mkdir()
            save_json(args.out_dir / "catalog.json", catalog)
            result = catalog["report"]
            save_json(args.out_dir / "sync-report.json", result)
        elif args.command == "search":
            result = search(read_catalog(args.catalog), args.query, args.library, args.limit, args.offset)
        else:
            result = arrange(configuration(args.config), read_catalog(args.catalog), read_json(args.layout, 128 * 1024),
                             args.project_root.resolve(strict=True), args.out_dir.resolve())
        print(json.dumps(result, ensure_ascii=True, allow_nan=False))
    except KeyboardInterrupt:
        return 0
    except (OSError, ValueError, KeyError, TypeError, RecursionError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
