"""Check the Windows REAPER exchange through the packaged GAW tools."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

from test_audio_mix import tone


TOOLS = Path(os.environ.get("GAW_REAPER_TOOLS", Path(__file__).parent)).resolve()
CONVERTER = os.environ.get("GAW_TEST_PROJECTCONVERTER")
JAVA = os.environ.get("GAW_TEST_PROJECTCONVERTER_JAVA")


class ReaperExchangeTest(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()

    def mcp(self, *calls):
        requests = [{"jsonrpc": "2.0", "id": i, "method": "tools/call",
                     "params": {"name": name, "arguments": args}} for i, (name, args) in enumerate(calls)]
        args = [sys.executable, "-B", TOOLS / "gaw_mcp.py", "--root", self.root,
                "--audio-library-config", self.root / "libraries.json"]
        if CONVERTER:
            args.extend(["--projectconverter-lib", CONVERTER])
        if JAVA:
            args.extend(["--projectconverter-java", JAVA])
        reply = subprocess.run(args, input="".join(json.dumps(req) + "\n" for req in requests),
                               capture_output=True, text=True, check=True, timeout=180)
        return [json.loads(line)["result"] for line in reply.stdout.splitlines()]

    def save(self, path, value):
        (self.root / path).write_text(json.dumps(value), encoding="utf-8")

    def report(self, name, **args):
        [result] = self.mcp((name, args))
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]["report"]

    def test_reaper_media_cannot_escape_the_project(self):
        outside = TemporaryDirectory()
        self.addCleanup(outside.cleanup)
        wave = Path(outside.name) / "private.wav"
        tone(wave, 330, .23, 24000)
        project = self.root / "outside.rpp"
        project.write_text(f'<REAPER_PROJECT 0.1 "7.86/win64"\n <TRACK\n  <ITEM\n   <SOURCE WAVE\n'
                           f'    "FILE" "{wave.as_posix()}"\n   >\n  >\n >\n>\n', encoding="utf-8")
        [result] = self.mcp(("gaw_audio_reaper_import", {"project": project.name, "output": "imported"}))
        self.assertTrue(result.get("isError"), result)
        self.assertIn("outside the audio project", json.dumps(result))
        self.assertFalse((self.root / "imported").exists())

    @unittest.skipUnless(CONVERTER and shutil.which("ffmpeg"), "ProjectConverter and FFmpeg required")
    def test_reaper_revision_round_trip(self):
        sources = self.root / "strings"
        sources.mkdir()
        wave = sources / "Violin room.wav"
        tone(wave, 440, .19, 24000)
        self.save("strings/gaw-stems.json", {"schema_version": 1, "stems": [
            {"id": "vln-room", "path": wave.name, "mic": "Room", "origin": {"sample": 0, "rate": 48000}}]})
        self.report("gaw_audio_library_add", id="strings", label="Strings", directory="strings")
        self.report("gaw_audio_library_sync", output="catalog")
        [source] = self.report("gaw_audio_library_search", catalog="catalog/catalog.json")["results"]
        self.save("layout.json", {"clips": [{"id": source["id"], "name": "Violin room", "at_sample": 7200,
            "in_sample": 301, "out_sample": 14402, "fade_in_samples": 125, "fade_out_samples": 902,
            "gain_db": -5, "pan": -.2}], "loop": {"start_sample": 7500, "end_sample": 20400},
            "minimum_samples": 25000})
        self.report("gaw_audio_library_arrange", catalog="catalog/catalog.json", layout="layout.json", output="approved")
        handoff = self.report("gaw_audio_reaper_export", session="approved/mix-session.json", output="handoff")
        self.assertTrue((self.root / handoff["project"]).is_file())
        with ZipFile(self.root / handoff["archive"]) as bundle:
            self.assertEqual(bundle.testzip(), None)
            bundle.extractall(self.root / "received")
        edited = self.root / "received" / Path(handoff["project"]).name
        rpp = edited.read_text(encoding="utf-8")
        rpp, count = re.subn(r"(?m)^(\s*POSITION )[^\r\n]+", r"\g<1>0.16\n      LOOP 1", rpp)
        self.assertEqual(count, 1)
        edited.write_text(rpp, encoding="utf-8")
        restored = self.report("gaw_audio_reaper_import", project=edited.relative_to(self.root).as_posix(),
                               reference=handoff["reference"], output="returned")
        self.assertEqual(restored["linked_library_sources"], 1)
        self.assertEqual(restored["source_reaper"]["sha256"], hashlib.sha256(edited.read_bytes()).hexdigest())
        result = json.loads((self.root / restored["session"]).read_bytes())
        [clip] = result["tracks"]
        for field, expected in {
            "name": "Violin room", "at_sample": 7680, "in_sample": 301, "out_sample": 14402,
            "fade_in_samples": 125, "fade_out_samples": 902, "gain_db": -5, "pan": -.2,
        }.items():
            if field in ("gain_db", "pan"):
                self.assertAlmostEqual(clip[field], expected, delta=0.0001, msg=field)
            else:
                self.assertEqual(clip[field], expected, field)
        self.assertEqual(result["loop"], {"start_sample": 7500, "end_sample": 20400})
        self.assertEqual(result["minimum_samples"], 25000)
        review = self.report("gaw_audio_library_review_stems", catalog="catalog/catalog.json",
                             session=restored["session"])
        self.assertEqual(review["sources"][0]["status"], "unchanged")


if __name__ == "__main__":
    unittest.main()
