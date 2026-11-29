"""Verify incremental indexing, scoped MCP imports, and browser audio requests."""

from array import array
import hashlib
from http.client import HTTPConnection
import json
import math
import os
from pathlib import Path
import shutil
from struct import pack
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


def add_wave_chunk(path, name, data):
    original = path.read_bytes()
    body = original[8:] + name + pack("<I", len(data)) + data + b"\0" * (len(data) % 2)
    path.write_bytes(b"RIFF" + pack("<I", len(body)) + body)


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

    def test_plan_logged_starts_keeps_pickups_and_converts_sample_rates(self):
        (self.source / "gaw-stems.json").write_text(json.dumps({"schema_version": 1, "stems": [
            {"id": "viola", "path": "Viola.wav", "origin": {"sample": -240, "rate": 48000}},
            {"id": "cello", "path": "Cello.wav", "origin": {"sample": 441, "rate": 44100}},
        ]}), encoding="utf-8")
        catalog = self.build_catalog()
        [found] = self.mcp(("gaw_audio_library_search", {"catalog": catalog.relative_to(self.root).as_posix()}))
        ids = {row["path"]: row["id"] for row in found["structuredContent"]["report"]["results"]}
        [plan] = self.mcp(("gaw_audio_library_place_stems", {"catalog": "first/catalog.json",
                         "assets": [ids["Viola.wav"], ids["Cello.wav"]]}))
        self.assertFalse(plan.get("isError"), plan)
        report = plan["structuredContent"]["report"]
        self.assertEqual(report["preroll_samples"], 240)
        self.assertEqual(report["layout"], {"sample_rate": 48000, "clips": [
            {"id": ids["Viola.wav"], "at_sample": 0}, {"id": ids["Cello.wav"], "at_sample": 720},
        ]})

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

    def test_ucs_upgrade_searches_synonyms_for_tagged_filenames(self):
        wood = "woodhndl_Lid_JD_Library.wav"
        (self.source / "Cello.wav").rename(self.source / wood)
        (self.source / "Viola.wav").rename(self.source / "Lid_WOODHndl.wav")
        first = self.build_catalog()
        legacy = json.loads(first.read_text(encoding="utf-8"))
        legacy.pop("ucs_overrides", None)
        for row in legacy["assets"]:
            row.pop("ucs", None)
        first.write_text(json.dumps(legacy), encoding="utf-8")

        synced, found, lookup = self.mcp(
            ("gaw_audio_library_sync", {"previous": "first/catalog.json", "output": "classified"}),
            ("gaw_audio_library_search", {"catalog": "classified/catalog.json", "query": "operate", "category": "wood"}),
            ("gaw_audio_library_ucs_lookup", {"query": "operate", "category": "wood"}),
        )
        self.assertFalse(synced.get("isError"), synced)
        self.assertFalse(found.get("isError"), found)
        self.assertFalse(lookup.get("isError"), lookup)
        self.assertEqual(synced["structuredContent"]["report"]["changed"], 0)
        report = found["structuredContent"]["report"]
        self.assertEqual([row["path"] for row in report["results"]], [wood])
        self.assertEqual(report["results"][0]["ucs"], {"cat_id": "WOODHndl", "source": "filename",
                                                       "category": "WOOD", "subcategory": "HANDLE"})
        taxonomy = lookup["structuredContent"]["report"]
        self.assertEqual(taxonomy["version"], "8.2.1")
        self.assertIn("WOODHndl", [row["cat_id"] for row in taxonomy["results"]])

    def test_ucs_explicit_wave_metadata_precedes_filename(self):
        wave_xml = self.source / "FIREBurn_Drip_JD_Library.wav"
        wave_info = self.source / "WOODHndl_Anvil_JD_Library.wav"
        (self.source / "Cello.wav").rename(wave_xml)
        (self.source / "Viola.wav").rename(wave_info)
        add_wave_chunk(wave_xml, b"JUNK", b"x")
        add_wave_chunk(wave_xml, b"iXML", b"<BWFXML><USER><CatID>WATRDrip</CatID></USER></BWFXML>")
        add_wave_chunk(wave_info, b"LIST", b"INFOICAT" + pack("<I", 10) + b"METLImpt\0\0")
        before = wave_xml.read_bytes(), wave_info.read_bytes()
        first = self.build_catalog()
        rows = json.loads(first.read_text(encoding="utf-8"))["assets"]
        self.assertEqual([row.get("ucs") for row in rows], [
            {"cat_id": "WATRDrip", "source": "metadata"}, {"cat_id": "METLImpt", "source": "metadata"},
        ])
        self.assertEqual((wave_xml.read_bytes(), wave_info.read_bytes()), before)

    def test_ucs_override_follows_stable_id_and_is_copied_into_session_report(self):
        source = self.source / "WOODHndl_Lid.wav"
        (self.source / "Cello.wav").rename(source)
        self.write_manifest(source.name)
        first = self.build_catalog()
        asset = next(row for row in json.loads(first.read_text(encoding="utf-8"))["assets"] if row["path"] == source.name)
        identifier = asset["id"]
        original = source.read_bytes()
        path = "first/catalog.json"
        (self.root / "layout.json").write_text(json.dumps({"clips": [{"id": identifier}]}), encoding="utf-8")
        tagged, searched, arranged = self.mcp(
            ("gaw_audio_library_tag_ucs", {"catalog": path, "asset": identifier, "cat_id": "watrdrip"}),
            ("gaw_audio_library_search", {"catalog": path, "category": "water"}),
            ("gaw_audio_library_arrange", {"catalog": path, "layout": "layout.json", "output": "tagged"}),
        )
        for result in (tagged, searched, arranged):
            self.assertFalse(result.get("isError"), result)
        self.assertEqual([row["id"] for row in searched["structuredContent"]["report"]["results"]], [identifier])
        copied = arranged["structuredContent"]["report"]["sources"][0]
        self.assertEqual(copied["ucs"], {"cat_id": "WATRDrip", "source": "manual"})
        self.assertEqual(source.read_bytes(), original)
        self.assertEqual((self.root / "tagged" / copied["copy"]).read_bytes(), original)

        renamed = source.with_name("WOODBrk_Lid.wav")
        source.rename(renamed)
        self.write_manifest(renamed.name)
        synced = self.mcp(("gaw_audio_library_sync", {"previous": path, "output": "renamed"}))[0]
        self.assertFalse(synced.get("isError"), synced)
        self.source.rename(self.root / "disconnected")
        offline = self.mcp(("gaw_audio_library_sync", {"previous": "renamed/catalog.json", "output": "offline"}))[0]
        self.assertFalse(offline.get("isError"), offline)
        # A copied catalog is searchable without a live registry or library.
        snapshot = subprocess.run([sys.executable, "-B", TOOLS / "audio_library.py", "search", "--category", "WATER",
                                   "--catalog", self.root / "offline/catalog.json"], capture_output=True, text=True,
                                  check=True, timeout=10)
        self.assertEqual([(row["id"], row["path"]) for row in json.loads(snapshot.stdout)["results"]],
                         [(identifier, renamed.name)])
        offline_path = "offline/catalog.json"
        invalid, cleared, fallback = self.mcp(
            ("gaw_audio_library_tag_ucs", {"catalog": offline_path, "asset": identifier, "cat_id": "unknown"}),
            ("gaw_audio_library_tag_ucs", {"catalog": offline_path, "asset": identifier, "clear": True}),
            ("gaw_audio_library_search", {"catalog": offline_path, "category": "WOOD"}),
        )
        self.assertTrue(invalid.get("isError"), invalid)
        self.assertFalse(cleared.get("isError"), cleared)
        self.assertFalse(fallback.get("isError"), fallback)
        restored = fallback["structuredContent"]["report"]["results"][0]
        self.assertEqual(restored["ucs"]["cat_id"], "WOODBrk")
        self.assertEqual(restored["ucs"]["source"], "filename")
        report = json.loads((self.root / "tagged/import-report.json").read_text(encoding="utf-8"))
        self.assertEqual(report["sources"][0]["ucs"], copied["ucs"])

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

    def write_manifest(self, path, start=0):
        (self.source / "gaw-stems.json").write_text(json.dumps({"schema_version": 1, "stems": [
            {"id": "cello-close", "path": path, "origin": {"sample": start, "rate": 48000}, "mic": "Close"}
        ]}), encoding="utf-8")

    def prepare_review(self):
        first = self.build_catalog()
        assets = {asset["path"]: asset["id"] for asset in json.loads(first.read_text())["assets"]}
        layout = {"clips": [
            {"id": assets["Cello.wav"], "name": "Cello", "at_sample": 2000, "fade_out_samples": 200},
            {"id": assets["Cello.wav"], "name": "Cello pickup", "out_sample": 5000, "pan": -0.2,
             "window": {"start_sample": 200, "end_sample": 4000}},
            {"id": assets["Viola.wav"], "name": "Viola", "gain_db": -4},
        ], "loop": {"start_sample": 2000, "end_sample": 18000}}
        (self.root / "layout.json").write_text(json.dumps(layout), encoding="utf-8")
        arranged = self.mcp(("gaw_audio_library_arrange", {"catalog": "first/catalog.json", "layout": "layout.json",
                                                          "output": "approved"}))[0]
        self.assertFalse(arranged.get("isError"), arranged)

    def sync_and_review(self, destination):
        synced, reviewed = self.mcp(
            ("gaw_audio_library_sync", {"previous": "first/catalog.json", "output": destination}),
            ("gaw_audio_library_review_stems", {"catalog": f"{destination}/catalog.json", "session": "approved/mix-session.json"}),
        )
        self.assertFalse(synced.get("isError"), synced)
        self.assertFalse(reviewed.get("isError"), reviewed)
        return synced["structuredContent"]["report"], reviewed["structuredContent"]["report"]

    def test_revised_manifest_stem_can_be_renamed_without_changing_saved_edits(self):
        self.write_manifest("Cello.wav")
        self.prepare_review()
        before = self.root / "approved/mix-session.json"
        original = json.loads(before.read_text(encoding="utf-8"))
        old_source = self.root / original["tracks"][0]["file"]
        old_bytes = old_source.read_bytes()
        revised = self.source / "Cello with room edit.wav"
        (self.source / "Cello.wav").rename(revised)
        tone(revised, seconds=.5, frequency=244)
        self.write_manifest(revised.name)

        synced, review = self.sync_and_review("updated")
        self.assertEqual((synced["added"], synced["changed"], synced["removed"]), (0, 1, 0))
        item, untouched = review["sources"]
        self.assertEqual(item["status"], "ready", item)
        self.assertEqual(item["approved"]["id"], item["candidate"]["id"])
        self.assertEqual(item["candidate"]["path"], revised.name)
        self.assertEqual((item["approved_frames"], item["candidate_frames"]), (16800, 24000))
        self.assertEqual(item["tracks"], [0, 1])
        self.assertEqual(item["source_ends"], [16800, 5000])
        self.assertEqual(untouched["status"], "unchanged")
        tagged, result = self.mcp(
            ("gaw_audio_library_tag_ucs", {"catalog": "updated/catalog.json",
                                           "asset": item["candidate"]["id"], "cat_id": "MUSCStr"}),
            ("gaw_audio_library_revise_stems", {"catalog": "updated/catalog.json", "session": "approved/mix-session.json",
                                                "approvals": [item["approval"]], "output": "new-take"}),
        )
        self.assertFalse(tagged.get("isError"), tagged)
        self.assertFalse(result.get("isError"), result)
        report = result["structuredContent"]["report"]
        self.assertEqual(report["copies"], 1)
        self.assertEqual(report["revision"]["base_session"], "approved/mix-session.json")
        self.assertEqual(report["sources"][0]["sha256"], hashlib.sha256(revised.read_bytes()).hexdigest())
        self.assertEqual(report["sources"][0]["ucs"], {"cat_id": "MUSCStr", "source": "manual"})
        after = json.loads((self.root / "new-take/mix-session.json").read_text(encoding="utf-8"))
        self.assertEqual(after["loop"], original["loop"])
        self.assertEqual(after["master"], original["master"])
        self.assertEqual(after["tracks"][2], original["tracks"][2])
        for i, end in enumerate((16800, 5000)):
            self.assertEqual(after["tracks"][i], {**original["tracks"][i], "out_sample": end,
                                                 "file": after["tracks"][0]["file"]})
        self.assertEqual((self.root / after["tracks"][0]["file"]).read_bytes(), revised.read_bytes())
        self.assertEqual(old_source.read_bytes(), old_bytes)
        self.assertEqual(json.loads(before.read_text(encoding="utf-8")), original)

        self.write_manifest(revised.name, start=480)
        _, conflict = self.sync_and_review("shifted-origin")
        self.assertEqual(conflict["sources"][0]["status"], "conflict")
        self.assertIn("origin", conflict["sources"][0]["detail"])

    def test_legacy_copy_rejects_short_and_stale_replacements(self):
        self.prepare_review()
        report = self.root / "approved/import-report.json"
        legacy = json.loads(report.read_text(encoding="utf-8"))
        for row in legacy["sources"]:
            row.pop("sha256")
        report.write_text(json.dumps(legacy), encoding="utf-8")
        cello = self.source / "Cello.wav"
        tone(cello, seconds=.25)
        _, review = self.sync_and_review("shortened")
        item = review["sources"][0]
        self.assertEqual(item["status"], "conflict")
        self.assertNotIn("approval", item)

        tone(cello, seconds=.5, frequency=222)
        _, review = self.sync_and_review("current")
        item = review["sources"][0]
        self.assertEqual(item["status"], "ready")
        stamp = cello.stat()
        tone(cello, seconds=.5, frequency=333)
        os.utime(cello, ns=(stamp.st_atime_ns, stamp.st_mtime_ns))
        rejected = self.mcp(("gaw_audio_library_revise_stems", {"catalog": "current/catalog.json",
                                                              "session": "approved/mix-session.json",
                                                              "approvals": [item["approval"]], "output": "stale"}))[0]
        self.assertTrue(rejected["isError"], rejected)
        self.assertIn("Review the updates again", rejected["content"][0]["text"])
        self.assertFalse((self.root / "stale").exists())

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is needed for audio comparisons")
    def test_stem_comparison_renders_a_selected_candidate_with_its_revision_provenance(self):
        self.prepare_review()
        original = (self.root / "approved/mix-session.json").read_bytes()
        tone(self.source / "Cello.wav", seconds=.5, frequency=375)
        _, review = self.sync_and_review("updated")
        item = review["sources"][0]
        result = self.mcp(("gaw_audio_library_compare_stems", {"catalog": "updated/catalog.json",
                                                              "session": "approved/mix-session.json",
                                                              "approvals": [item["approval"]], "output": "comparison"}))[0]
        self.assertFalse(result.get("isError"), result)
        payload = result["structuredContent"]
        self.assertEqual(payload["report"]["revision"]["changes"][0]["approval"], item["approval"])
        self.assertEqual(payload["report"]["revision"]["base_session"], "approved/mix-session.json")
        self.assertEqual(payload["report"]["sample_frames"], 16000)
        self.assertEqual(set(payload["artifacts"]), {
            "comparison/approved.wav", "comparison/candidate.wav", "comparison/comparison.html", "comparison/compare-report.json"
        })
        self.assertEqual((self.root / "approved/mix-session.json").read_bytes(), original)
        self.assertFalse(any(path.name.startswith("gaw-stem-compare-") for path in self.root.iterdir()))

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
