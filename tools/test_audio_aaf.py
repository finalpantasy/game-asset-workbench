"""Verify audio pagination and embedded essence in an AAF handoff."""

import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from test_audio_mix import tone


TOOLS = Path(os.environ.get("GAW_AAF_TOOLS", Path(__file__).parent)).resolve()


@unittest.skipUnless(importlib.util.find_spec("aaf2") and shutil.which("ffmpeg"), "pyaaf2 and FFmpeg required")
class AafExchangeTest(unittest.TestCase):
    def test_aaf_embeds_audible_prints_at_exact_sample_positions(self):
        import aaf2

        with TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            tone(root / "cello.wav", 330, .15, 4000)
            tone(root / "horn.wav", 180, .98, 8000)
            tracks = [
                {"file": "cello.wav", "name": "Cello room", "at_sample": 481, "in_sample": 37, "out_sample": 3037},
                {"file": "horn.wav", "name": "Horn close", "at_sample": 3917, "gain_db": 12, "pan": 1},
                {"file": "cello.wav", "name": "Muted reference", "mute": True},
            ]
            (root / "session.json").write_text(json.dumps({"schema_version": 1, "tracks": tracks}), encoding="utf-8")
            request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                "name": "gaw_audio_aaf_export", "arguments": {"session": "session.json", "output": "handoff.aaf"}}}
            result = subprocess.run([sys.executable, "-B", TOOLS / "gaw_mcp.py", "--root", root],
                                    input=json.dumps(request) + "\n", check=True, text=True, capture_output=True, timeout=90)
            response = json.loads(result.stdout)["result"]
            self.assertFalse(response.get("isError"), response)
            report = response["structuredContent"]["report"]
            self.assertLess(report["gain_offset_db"], -10)
            self.assertEqual(report["omitted_tracks"], ["Muted reference"])
            with aaf2.open(root / report["file"], "r") as handoff:
                [composition] = handoff.content.compositionmobs()
                slots = list(composition.slots)
                self.assertEqual([slot.name for slot in slots], ["Cello room", "Horn close"])
                for slot, position, frames in zip(slots, [481, 3917], [3000, 8000], strict=True):
                    self.assertEqual(slot.edit_rate, 48000)
                    filler, clip = slot.segment.components
                    self.assertEqual(filler.length, position)
                    self.assertEqual(clip.operation.name, "OperationDef_AudioChannelCombiner")
                    self.assertEqual(clip.length, frames)
                    self.assertEqual(len(clip.segments), 2)
                    data = []
                    for channel in clip.segments:
                        self.assertEqual((channel.start, channel.length), (0, frames))
                        source = channel.slot.segment.mob
                        descriptor = source.descriptor
                        self.assertEqual((descriptor["Channels"].value, descriptor["QuantizationBits"].value), (1, 24))
                        essence = handoff.content.essencedata[source.mob_id]
                        data.append(essence.open("r").read())
                        self.assertEqual(len(data[-1]), frames * 3)
                    if slot.name == "Horn close":
                        self.assertEqual(data[0], bytes(frames * 3))
                        self.assertNotEqual(data[1], data[0])


if __name__ == "__main__":
    unittest.main()
