"""Exercise portable audio sessions and external DAWproject arrangements."""

import hashlib
import json
import os
from pathlib import Path
import shutil
from struct import pack
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from xml.etree import ElementTree as ET
from zipfile import ZIP_DEFLATED, ZipFile

from test_audio_mix import tone


TOOLS = Path(os.environ.get("GAW_DAWPROJECT_TOOLS", Path(__file__).parent)).resolve()


@unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is needed to move and compare audio media")
class DawProjectTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        tone(self.root / "stem.wav", 330, .28, 24000)
        tone(self.root / "room.wav", 420, .19, 24000)

    def call(self, name, **args):
        request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": name, "arguments": args}}
        process = subprocess.run([sys.executable, "-B", TOOLS / "gaw_mcp.py", "--root", self.root,
                                  "--audio-library-config", self.root / "libraries.json"],
                                 input=json.dumps(request) + "\n", text=True, capture_output=True,
                                 check=True, timeout=120)
        return json.loads(process.stdout)["result"]

    def success(self, name, **args):
        result = self.call(name, **args)
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]["report"]

    def save(self, name, spec):
        (self.root / name).write_text(json.dumps(spec), encoding="utf-8")

    def linked_session(self, *, clip=None, master=None):
        library = self.root / "recordings"
        library.mkdir()
        source = library / "cello-close.wav"
        shutil.copyfile(self.root / "stem.wav", source)
        stem = {"id": "cello-close", "origin": {"sample": 0, "rate": 48000}, "mic": "Close"}
        self.save("recordings/gaw-stems.json", {"schema_version": 1, "stems": [{**stem, "path": source.name}]})
        self.success("gaw_audio_library_add", id="strings", label="Live Strings", directory="recordings")
        self.success("gaw_audio_library_sync", output="catalog")
        catalog = "catalog/catalog.json"
        [row] = self.success("gaw_audio_library_search", catalog=catalog)["results"]
        self.success("gaw_audio_library_tag_ucs", catalog=catalog, asset=row["id"], cat_id="MUSCStr")
        layout = {"sample_rate": 48000, "clips": [{"id": row["id"], "at_sample": 1200, **(clip or {})}]}
        if master:
            layout["master"] = master
        self.save("layout.json", layout)
        self.success("gaw_audio_library_arrange", catalog=catalog, layout="layout.json", output="linked")
        return source, row["id"]

    def test_native_round_trip_keeps_the_library_link_and_ucs_tag(self):
        source, identifier = self.linked_session()
        self.success("gaw_audio_dawproject_export", session="linked/mix-session.json", output="handoff.dawproject")
        restored = self.success("gaw_audio_dawproject_import", project="handoff.dawproject", output="restored")
        self.assertEqual(restored["mode"], "gaw_round_trip")
        self.assertEqual(restored["linked_library_sources"], 1)
        report = json.loads((self.root / "restored/import-report.json").read_bytes())
        [record] = report["sources"]
        self.assertEqual((record["id"], record["path"], record["stem"]["mic"]), (identifier, source.name, "Close"))
        self.assertEqual(record["stem"]["origin"], {"sample": 0, "rate": 48000})
        self.assertEqual(record["ucs"], {"cat_id": "MUSCStr", "source": "manual"})
        review = self.success("gaw_audio_library_review_stems", catalog="catalog/catalog.json",
                              session="restored/mix-session.json")
        self.assertEqual(review["sources"][0]["status"], "unchanged")

    def test_rewrapped_return_can_find_and_replace_its_original_take(self):
        source, identifier = self.linked_session()
        self.success("gaw_audio_dawproject_export", session="linked/mix-session.json", output="handoff.dawproject")
        with ZipFile(self.root / "handoff.dawproject") as original, ZipFile(self.root / "edited.dawproject", "x") as edited:
            document = ET.fromstring(original.read("project.xml"))
            document.find("Application").set("name", "Audio test editor")
            document.find(".//Clip").set("time", "0.25")
            media = document.find(".//Audio/File")
            wav = original.read(media.get("path"))
            body = wav[8:] + b"JUNK" + pack("<I", 4) + b"wrap"
            rewrapped = wav[:4] + pack("<I", len(body)) + body
            media.set("path", "Audio/Editor Import.wav")
            edited.writestr(media.get("path"), rewrapped)
            edited.writestr("project.xml", ET.tostring(document, encoding="utf-8"))
        restored = self.success("gaw_audio_dawproject_import", project="edited.dawproject", output="returned",
                                reference="handoff.dawproject")
        self.assertEqual((restored["mode"], restored["linked_library_sources"]), ("dawproject", 1))
        imported = json.loads((self.root / "returned/mix-session.json").read_bytes())
        self.assertEqual(imported["tracks"][0]["at_sample"], 12000)
        report = json.loads((self.root / "returned/import-report.json").read_bytes())
        [record] = report["sources"]
        self.assertEqual(record["id"], identifier)
        self.assertEqual(record["sha256"], hashlib.sha256(rewrapped).hexdigest())
        self.assertEqual(record["library_sha256"], hashlib.sha256(source.read_bytes()).hexdigest())
        review = self.success("gaw_audio_library_review_stems", catalog="catalog/catalog.json",
                              session="returned/mix-session.json")
        self.assertEqual(review["sources"][0]["status"], "unchanged")

        source.rename(source.with_name("cello-close-2.wav"))
        updated_wave = source.with_name("cello-close-2.wav")
        tone(updated_wave, 392, .28, 25000)
        manifest = json.loads((source.parent / "gaw-stems.json").read_bytes())
        manifest["stems"][0]["path"] = updated_wave.name
        self.save("recordings/gaw-stems.json", manifest)
        self.success("gaw_audio_library_sync", previous="catalog/catalog.json", output="catalog-2")
        args = {"catalog": "catalog-2/catalog.json", "session": "returned/mix-session.json"}
        [candidate] = self.success("gaw_audio_library_review_stems", **args)["sources"]
        self.assertEqual(candidate["status"], "ready")
        approved = self.success("gaw_audio_library_revise_stems", **args,
                                approvals=[candidate["approval"]], output="revision")
        self.assertEqual(approved["sources"][0]["id"], identifier)
        resolved = json.loads((self.root / "revision/mix-session.json").read_bytes())
        self.assertEqual(resolved["tracks"][0]["at_sample"], 12000)
        self.assertEqual((self.root / resolved["tracks"][0]["file"]).read_bytes(), updated_wave.read_bytes())

    def test_printed_audio_keeps_its_origin_without_offering_a_raw_replacement(self):
        _, identifier = self.linked_session(clip={"eq": [{"frequency_hz": 400, "gain_db": -3, "q": 1}]})
        self.success("gaw_audio_dawproject_export", session="linked/mix-session.json", output="handoff.dawproject")
        with ZipFile(self.root / "handoff.dawproject") as original, ZipFile(self.root / "printed.dawproject", "x") as edited:
            xml = ET.fromstring(original.read("project.xml"))
            xml.find(".//Clip").set("time", "0.25")
            for name in original.namelist():
                edited.writestr(name, ET.tostring(xml, encoding="utf-8") if name == "project.xml" else original.read(name))
        returned = self.success("gaw_audio_dawproject_import", project="printed.dawproject", output="printed")
        self.assertEqual(returned["linked_library_sources"], 0)
        self.assertEqual(returned["derived_library_sources"], 1)
        review = self.success("gaw_audio_library_review_stems", catalog="catalog/catalog.json",
                              session="printed/mix-session.json")
        [record] = review["sources"]
        self.assertEqual(record["approved"]["id"], identifier)
        self.assertEqual(record["approved"]["transform"], "printed")
        self.assertEqual(record["status"], "conflict")
        self.assertNotIn("approval", record)

    def test_unchanged_package_reopens_with_identical_premaster_and_master(self):
        self.save("base.json", {
            "schema_version": 1, "sample_rate": 48000, "minimum_samples": 28400,
            "tracks": [
                {"file": "stem.wav", "name": "Close", "at_sample": 7021, "in_sample": 1201, "out_sample": 12413,
                 "window": {"start_sample": 326, "end_sample": 9789}, "fade_in_samples": 1598,
                 "fade_out_samples": 906, "gain_db": -5, "pan": .13,
                 "eq": [{"frequency_hz": 400, "gain_db": -2, "q": 1}]},
                {"file": "room.wav", "name": "Room", "at_sample": 8034, "fade_out_samples": 3000, "gain_db": -7,
                 "out_sample": 18400},
            ],
            "master": {"gain_db": -2, "target_lufs": -20, "compressor": {"threshold_db": -22, "ratio": 2}},
            "loop": {"start_sample": 7021, "end_sample": 22147},
        })
        self.success("gaw_audio_dawproject_export", session="base.json", output="handoff.dawproject")
        archive = self.root / "handoff.dawproject"
        with ZipFile(archive) as package:
            xml = ET.fromstring(package.read("project.xml"))
            self.assertEqual(xml.attrib["version"], "1.0")
            self.assertEqual(xml.find("Arrangement/Lanes").attrib["timeUnit"], "seconds")
            clips = xml.findall(".//Clip")
            self.assertEqual([round(float(clip.attrib["time"]) * 48000) for clip in clips], [7021, 8034])
            for member in xml.findall(".//Audio/File"):
                self.assertIn(member.get("path"), package.namelist())
        restored = self.success("gaw_audio_dawproject_import", project="handoff.dawproject", output="restored")
        self.assertEqual(restored["mode"], "gaw_round_trip")
        self.success("gaw_audio_mix", session="base.json", output="original-mix")
        self.success("gaw_audio_mix", session="restored/mix-session.json", output="restored-mix")
        for file in ("premaster.wav", "master.wav"):
            self.assertEqual((self.root / "original-mix" / file).read_bytes(),
                             (self.root / "restored-mix" / file).read_bytes())

    def external(self, filename, audio_path="audio/cell.wav"):
        xml = f'''<?xml version="1.0"?>
<Project version="1.0">
  <Application name="Audio test editor" version="1.0"/>
  <Transport><Tempo unit="bpm" value="120"/></Transport>
  <Structure><Track id="t1" contentType="audio" name="Cello">
    <Channel id="c1" audioChannels="2" role="regular">
      <Pan unit="normalized" value="0.75"/>
      <Volume unit="linear" value="0.5"/>
    </Channel>
  </Track></Structure>
  <Arrangement><Lanes timeUnit="beats"><Lanes track="t1"><Clips>
    <Clip time="2" duration="0.5" contentTimeUnit="beats" playStart="0.25">
      <Clips><Clip time="0" duration="0.9" contentTimeUnit="seconds" playStart="0.05"
          fadeTimeUnit="seconds" fadeInTime="0.15" fadeOutTime="0.02">
        <Audio channels="1" duration="0.5" sampleRate="48000" timeUnit="seconds">
          <File path="{audio_path}"/>
        </Audio>
      </Clip></Clips>
    </Clip>
  </Clips></Lanes></Lanes></Arrangement>
</Project>'''
        with ZipFile(self.root / filename, "x", ZIP_DEFLATED) as package:
            package.writestr("project.xml", xml)
            package.write(self.root / "stem.wav", audio_path)

    def test_reads_nested_beat_timeline_and_keeps_the_underlying_fade(self):
        self.external("vendor.dawproject")
        result = self.success("gaw_audio_dawproject_import", project="vendor.dawproject", output="from-daw")
        self.assertEqual(result["mode"], "dawproject")
        session = json.loads((self.root / "from-daw/mix-session.json").read_bytes())
        track = session["tracks"][0]
        self.assertEqual((track["at_sample"], track["in_sample"], track["out_sample"]), (48000, 2400, 24000))
        self.assertEqual(track["window"], {"start_sample": 6000, "end_sample": 18000})
        self.assertEqual((track["fade_in_samples"], track["fade_out_samples"]), (7200, 960))
        self.assertAlmostEqual(track["gain_db"], -6.0206, places=4)
        self.assertEqual(track["pan"], .5)

    def test_rejects_archive_paths_outside_the_package(self):
        self.external("unsafe.dawproject", "../outside.wav")
        rejected = self.call("gaw_audio_dawproject_import", project="unsafe.dawproject", output="never-created")
        self.assertTrue(rejected.get("isError"), rejected)
        self.assertFalse((self.root / "never-created").exists())

    def test_imports_a_constant_rate_audio_warp_at_its_beat_position(self):
        xml = '''<Project version="1.0">
          <Application name="Audio test editor" version="1.0"/>
          <Transport><Tempo unit="bpm" value="120"/></Transport>
          <Arrangement><Lanes timeUnit="beats"><Clips>
            <Clip time="2" duration="1.5">
              <Warps contentTimeUnit="seconds" timeUnit="beats">
                <Audio channels="1" duration="0.5" sampleRate="48000"><File path="audio/stem.wav"/></Audio>
                <Warp time="0" contentTime="0"/>
                <Warp time="1.5" contentTime="0.5"/>
              </Warps>
            </Clip>
          </Clips></Lanes></Arrangement>
        </Project>'''
        with ZipFile(self.root / "stretched.dawproject", "x", ZIP_DEFLATED) as package:
            package.writestr("project.xml", xml)
            package.write(self.root / "stem.wav", "audio/stem.wav")
        result = self.success("gaw_audio_dawproject_import", project="stretched.dawproject", output="stretched")
        self.assertTrue(any("stretching" in line for line in result["notices"]))
        report = self.success("gaw_audio_session_inspect", session="stretched/mix-session.json")
        [track] = report["session"]["tracks"]
        self.assertEqual((track["at_sample"], track["in_sample"], track["out_sample"]), (48000, 0, 36000))
        self.assertEqual(report["sources"][0]["samples"], 36000)

    def test_edited_xml_takes_precedence_over_saved_gaw_state(self):
        self.save("draft.json", {"schema_version": 1, "sample_rate": 48000,
                                 "tracks": [{"file": "stem.wav", "at_sample": 1200}]})
        self.success("gaw_audio_dawproject_export", session="draft.json", output="draft.dawproject")
        with ZipFile(self.root / "draft.dawproject") as before, ZipFile(self.root / "edited.dawproject", "x") as after:
            xml = ET.fromstring(before.read("project.xml"))
            xml.find(".//Clip").set("time", "0.25")
            for name in before.namelist():
                after.writestr(name, ET.tostring(xml, encoding="utf-8") if name == "project.xml" else before.read(name))
        result = self.success("gaw_audio_dawproject_import", project="edited.dawproject", output="return")
        self.assertEqual(result["mode"], "dawproject")
        session = json.loads((self.root / "return/mix-session.json").read_bytes())
        self.assertEqual(session["tracks"][0]["at_sample"], 12000)

    def test_changed_embedded_audio_cannot_restore_stale_mastering(self):
        self.linked_session(master={"target_lufs": -18})
        self.success("gaw_audio_dawproject_export", session="linked/mix-session.json", output="mix.dawproject")
        replacement = (self.root / "room.wav").read_bytes()
        with ZipFile(self.root / "mix.dawproject") as before, ZipFile(self.root / "replacement.dawproject", "x") as after:
            for member in before.namelist():
                after.writestr(member, replacement if member == "audio/source-01.wav" else before.read(member))
        result = self.success("gaw_audio_dawproject_import", project="replacement.dawproject", output="replacement")
        self.assertEqual(result["mode"], "dawproject")
        self.assertEqual(result["linked_library_sources"], 0)
        self.assertFalse((self.root / "replacement/import-report.json").exists())
        session = json.loads((self.root / "replacement/mix-session.json").read_bytes())
        self.assertIsNone(session["master"]["target_lufs"])
        self.assertEqual((self.root / session["tracks"][0]["file"]).read_bytes(), replacement)


if __name__ == "__main__":
    unittest.main(verbosity=2)
