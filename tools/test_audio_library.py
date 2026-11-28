"""Verify incremental indexing, scoped MCP imports, and browser audio requests."""

from array import array
from http.client import HTTPConnection
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
import unittest
import wave

TOOLS = Path(os.environ.get("GAW_LIBRARY_TOOLS", Path(__file__).parent)).resolve()
sys.path.insert(0, str(TOOLS))
from audio_library import Studio


def tone(path, seconds=.35, frequency=440):
    with wave.open(str(path), "wb") as output:
        output.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
        samples = array("h", (round(8000 * math.sin(math.tau * frequency * i / 48000))
                              for i in range(round(seconds * 48000))))
        if sys.byteorder != "little":
            samples.byteswap()
        output.writeframes(samples.tobytes())


class LibraryTest(unittest.TestCase):
    def setUp(self):
        self.work = TemporaryDirectory()
        self.addCleanup(self.work.cleanup)
        self.root = Path(self.work.name).resolve()
        self.source = self.root / "strings"
        self.source.mkdir()
        self.config = self.root / "libraries.json"
        tone(self.source / "Viola.wav")
        tone(self.source / "Cello.wav", frequency=220)

    def mcp(self, *calls):
        requests = [{"jsonrpc": "2.0", "id": i, "method": "tools/call",
                     "params": {"name": name, "arguments": args}} for i, (name, args) in enumerate(calls)]
        reply = subprocess.run([sys.executable, "-B", TOOLS / "gaw_mcp.py", "--root", self.root,
                                "--audio-library-config", self.config],
                               input="".join(json.dumps(req) + "\n" for req in requests),
                               capture_output=True, text=True, check=True, timeout=180)
        return [json.loads(line)["result"] for line in reply.stdout.splitlines()]

    def build_catalog(self):
        added, synced = self.mcp(
            ("gaw_audio_library_add", {"id": "strings", "label": "Strings", "directory": "strings"}),
            ("gaw_audio_library_sync", {"output": "first"}),
        )
        self.assertFalse(added.get("isError"), added)
        self.assertFalse(synced.get("isError"), synced)
        self.assertEqual(synced["structuredContent"]["report"]["added"], 2)
        return self.root / "first/catalog.json"

    def test_sync_updates_cached_metadata_and_retains_offline_catalog(self):
        first = self.build_catalog()
        before = json.loads(first.read_text(encoding="utf-8"))
        tone(self.source / "Viola.wav", seconds=.7)
        (self.source / "Cello.wav").rename(self.source / "Cello take 2.wav")
        synced, found = self.mcp(
            ("gaw_audio_library_sync", {"previous": "first/catalog.json", "output": "second"}),
            ("gaw_audio_library_search", {"catalog": "second/catalog.json", "query": "viola strings"}),
        )
        report = synced["structuredContent"]["report"]
        self.assertEqual((report["added"], report["changed"], report["removed"]), (1, 1, 1))
        viola = found["structuredContent"]["report"]["results"][0]
        self.assertEqual(viola["seconds"], .7)
        self.assertEqual(viola["id"], next(row["id"] for row in before["assets"] if row["path"] == "Viola.wav"))
        self.source.rename(self.root / "offline")
        offline = self.mcp(("gaw_audio_library_sync", {"previous": "second/catalog.json", "output": "offline-scan"}))[0]
        report = offline["structuredContent"]["report"]
        self.assertEqual(report["assets"], 2)
        self.assertFalse(report["libraries"][0]["online"])

    def test_arrange_preserves_sources_and_reuses_duplicate_clips(self):
        first = self.build_catalog()
        catalog = json.loads(first.read_text(encoding="utf-8"))
        item = catalog["assets"][0]
        original = (self.source / item["path"]).read_bytes()
        layout = {"clips": [{"id": item["id"], "pan": -1},
                            {"id": item["id"], "at_sample": 12000, "gain_db": -6}]}
        (self.root / "edit.json").write_text(json.dumps(layout), encoding="utf-8")
        result = self.mcp(("gaw_audio_library_arrange", {"catalog": "first/catalog.json", "layout": "edit.json",
                                                       "output": "take"}))[0]
        self.assertFalse(result.get("isError"), result)
        self.assertEqual(result["structuredContent"]["report"]["copies"], 1)
        session = json.loads((self.root / "take/mix-session.json").read_text(encoding="utf-8"))
        self.assertEqual(session["tracks"][0]["file"], session["tracks"][1]["file"])
        self.assertTrue(session["tracks"][0]["file"].startswith("take/stems/"))
        self.assertEqual((self.source / item["path"]).read_bytes(), original)
        self.assertEqual((self.root / session["tracks"][0]["file"]).read_bytes(), original)
        if shutil.which("ffmpeg"):
            reply = self.mcp(("gaw_audio_mix", {"session": "take/mix-session.json", "output": "bounce"}))[0]
            self.assertFalse(reply.get("isError"), reply)
            self.assertEqual(reply["structuredContent"]["report"]["sample_frames"], 28800)
        tone(self.source / item["path"], seconds=.9)
        stale = self.mcp(("gaw_audio_library_arrange", {"catalog": "first/catalog.json", "layout": "edit.json",
                                                      "output": "stale"}))[0]
        self.assertTrue(stale["isError"])
        self.assertIn("Sync the library", stale["content"][0]["text"])
        self.assertFalse((self.root / "stale").exists())

    def test_revision_can_reuse_project_audio_after_library_disconnection(self):
        first = self.build_catalog()
        asset = json.loads(first.read_text(encoding="utf-8"))["assets"][0]
        (self.root / "edit.json").write_text(json.dumps({"clips": [{"id": asset["id"]}]}), encoding="utf-8")
        parent = self.root / "sessions"
        parent.mkdir()
        imported = self.mcp(("gaw_audio_library_arrange", {"catalog": "first/catalog.json", "layout": "edit.json",
                                                         "output": "sessions/take"}))[0]
        self.assertFalse(imported.get("isError"), imported)
        original = parent / "take/mix-session.json"
        before = original.read_bytes()
        track = json.loads(before)["tracks"][0]
        self.source.rename(self.root / "offline")
        track["window"] = {"start_sample": 321, "end_sample": 16001}
        (self.root / "revision.json").write_text(json.dumps({"clips": [track]}), encoding="utf-8")
        copied = self.mcp(("gaw_audio_library_arrange", {"catalog": "first/catalog.json", "layout": "revision.json",
                                                       "output": "sessions/revision"}))[0]
        self.assertFalse(copied.get("isError"), copied)
        self.assertEqual(copied["structuredContent"]["report"]["copies"], 0)
        self.assertEqual(copied["structuredContent"]["report"]["reused"], 1)
        self.assertEqual(original.read_bytes(), before)
        self.assertEqual(json.loads((parent / "revision/mix-session.json").read_text())["tracks"], [track])

    def test_browser_ranges_and_origin_scope(self):
        from argparse import Namespace
        first = self.build_catalog()
        with Studio(Namespace(config=self.config, catalog=first, project_root=self.root, port=0)) as server:
            thread = Thread(target=server.serve_forever, daemon=True)
            thread.start()
            conn = HTTPConnection("127.0.0.1", server.server_port, timeout=10)
            try:
                conn.request("GET", "/")
                response = conn.getresponse()
                self.assertEqual(response.status, 404)
                response.read()
                prefix = "/" + server.token + "/"
                conn.request("GET", prefix + "catalog")
                data = json.loads(conn.getresponse().read())
                conn.request("GET", prefix + "audio/" + data["results"][0]["id"], headers={"Range": "bytes=0-11"})
                response = conn.getresponse()
                self.assertEqual(response.status, 206)
                self.assertEqual(response.read()[0:4], b"RIFF")
                conn.request("POST", prefix + "sync", body="{}", headers={"Origin": "https://example.com"})
                response = conn.getresponse()
                self.assertEqual(response.status, 403)
                response.read()
            finally:
                conn.close()
                server.shutdown()
                thread.join()


if __name__ == "__main__":
    unittest.main(verbosity=2)
