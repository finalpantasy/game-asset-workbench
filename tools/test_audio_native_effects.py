"""Exercise the packaged host through Studio and MCP with the pinned Transit fixtures."""

from argparse import Namespace
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
import unittest
from unittest.mock import patch
import wave


REPO = Path(__file__).resolve().parent.parent
TOOLS = Path(os.environ.get("GAW_TEST_NATIVE_TOOLS", REPO / "tools")).resolve()
FIXTURES = Path(os.environ.get("GAW_TEST_NATIVE_FIXTURES", REPO / "target/native-audio-fixtures")).resolve()
sys.path.insert(0, str(TOOLS))
from audio_library import Studio

FRAMES = 1_237
RATE = 48_000
LATENCY = 3
TAIL = 17
PCM = tuple(value for index in range(FRAMES) for value in (8_000 + index, -4_000 - index))


class NativeEffectsTest(unittest.TestCase):
    def setUp(self):
        work = TemporaryDirectory(prefix="gaw-native-effects-test-")
        self.addCleanup(work.cleanup)
        self.root = Path(work.name).resolve()
        self.audio = self.root / "lead.wav"
        with wave.open(str(self.audio), "wb") as stream:
            stream.setparams((2, 2, RATE, 0, "NONE", "not compressed"))
            stream.writeframes(struct.pack(f"<{len(PCM)}h", *PCM))
        self.audio_bytes = self.audio.read_bytes()
        self.fx_roots = {"GAW_VST3_DIR": str(FIXTURES / "vst3"), "GAW_CLAP_DIR": str(FIXTURES / "clap")}
        self.source = self.root / "sessions/base/mix-session.json"
        self.source.parent.mkdir(parents=True)
        self.source.write_text(json.dumps({
            "schema_version": 1, "sample_rate": RATE,
            "tracks": [
                {"name": "Lead", "file": "lead.wav", "at_sample": 60, "in_sample": 12, "out_sample": 1_200,
                 "fade_out_samples": 32},
                {"name": "Room", "file": "lead.wav", "gain_db": -5},
            ],
            "loop": {"start_sample": 300, "end_sample": 1_000},
        }), encoding="utf-8")
        self.source_bytes = self.source.read_bytes()

    def mcp(self, name, arguments):
        line = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                           "params": {"name": name, "arguments": arguments}})
        proc = subprocess.run([sys.executable, "-B", TOOLS / "gaw_mcp.py", "--root", self.root],
                              input=line + "\n", capture_output=True, text=True, check=True, timeout=45)
        reply = json.loads(proc.stdout)["result"]
        self.assertFalse(reply.get("isError"), reply)
        return reply["structuredContent"]["report"]

    def check_print(self, folder, gain):
        session = json.loads((folder / "mix-session.json").read_text(encoding="utf-8"))
        lead, room = session["tracks"]
        self.assertEqual((lead["at_sample"], lead["in_sample"], lead["out_sample"], lead["fade_out_samples"]),
                         (60, 12, 1_200, 32))
        self.assertEqual(room["file"], "lead.wav")
        self.assertEqual(room["gain_db"], -5)
        self.assertEqual(session["loop"], {"start_sample": 300, "end_sample": 1_000})
        printed = self.root / lead["file"]
        output = subprocess.run(["ffmpeg", "-v", "error", "-i", printed, "-map", "0:a:0", "-f", "f32le", "-"],
                                capture_output=True, check=True, timeout=15).stdout
        expected = [value / 32768 * gain for value in PCM[LATENCY * 2:]] + [0] * ((LATENCY + TAIL) * 2)
        values = struct.unpack(f"<{len(output) // 4}f", output)
        self.assertEqual(len(values), len(expected))
        self.assertLess(max(abs(a - b) for a, b in zip(values, expected)), 1e-6)
        self.assertEqual(self.source.read_bytes(), self.source_bytes)
        self.assertEqual(self.audio.read_bytes(), self.audio_bytes)
        return hashlib.sha256(printed.read_bytes()).hexdigest()

    def test_studio_and_mcp_print_the_same_recipe(self):
        config = Namespace(config=self.root / "libraries.json", catalog=self.root / "catalog.json",
                           project_root=self.root, port=0)
        with patch.dict(os.environ, self.fx_roots), Studio(config) as server:
            thread = Thread(target=server.serve_forever, daemon=True)
            thread.start()
            connection = HTTPConnection("127.0.0.1", server.server_port, timeout=40)
            prefix = "/" + server.token + "/"

            def request(route, payload=None, status=200):
                method = "GET" if payload is None else "POST"
                headers = {"Origin": f"http://127.0.0.1:{server.server_port}", "Content-Type": "application/json"}
                connection.request(method, prefix + route, body=None if payload is None else json.dumps(payload),
                                   headers=headers)
                response = connection.getresponse()
                data = json.loads(response.read())
                self.assertEqual(response.status, status, data)
                return data

            try:
                self.assertTrue(request("revisions")["native_effects"])
                installed = request("native-bundles")["bundles"]
                self.assertEqual({entry["format"] for entry in installed}, {"clap", "vst3"})
                mcp_bundles = self.mcp("gaw_audio_plugin_list", {})["bundles"]
                self.assertEqual(installed, mcp_bundles)
                original = request("open?name=base")
                for entry in installed:
                    kind, bundle = entry["format"], entry["bundle"]
                    with self.subTest(kind=kind):
                        plugins = request("native-inspect", {"bundle": bundle})["plugins"]
                        effect = next(item for item in plugins if item["name"] == "Fixture Gain")
                        details = request("native-inspect", {"bundle": bundle, "effect_id": effect["id"]})
                        gain = next(param for param in details["effect"]["params"] if param["id"] == "7")
                        self.assertEqual((gain["min"], gain["max"]), (0, 2))
                        recipe = {"schema_version": 1, "bundle": bundle, "effect_id": effect["id"],
                                  "plugin_sha256": details["plugin_sha256"], "parameters": {"7": 1.5},
                                  "tail_samples": TAIL}
                        name = "Studio-" + kind
                        draft = {"base": "base", "name": name, "track": 0, "recipe": recipe,
                                 "session_sha256": original["session_sha256"]}
                        failed = {**draft, "recipe": {**recipe, "plugin_sha256": "0" * 64}}
                        self.assertIn("changed", request("native-apply", failed, status=400)["error"])
                        folder = self.root / "sessions" / name
                        self.assertFalse(folder.exists())
                        result = request("native-apply", draft)
                        self.assertEqual(result["latency_samples"], LATENCY)
                        self.assertEqual(result["sample_frames"], FRAMES + TAIL)
                        saved = request("open?name=" + name)
                        self.assertEqual(saved["effect_kind"], "native")
                        self.assertTrue(saved["effect_settings"].endswith("effect-settings.json"))
                        digest = self.check_print(folder, gain=1.5)
                        mcp_name = "MCP-" + kind
                        receipt = self.mcp("gaw_audio_plugin_apply", {
                            "session": "sessions/base/mix-session.json", "track": 0,
                            "recipe": f"sessions/{name}/effect-settings.json", "output": f"sessions/{mcp_name}",
                        })
                        self.assertEqual(receipt["processed_sha256"], digest)
                        self.assertEqual(self.check_print(self.root / "sessions" / mcp_name, gain=1.5), digest)
            finally:
                connection.close()
                server.shutdown()
                thread.join()


if __name__ == "__main__":
    unittest.main(verbosity=2)
