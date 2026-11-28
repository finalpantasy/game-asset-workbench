"""Exercise MCP stdio and, with GAW_TEST_BIN set, the native tool behind it."""

import json
import os
import runpy
import struct
import subprocess
import sys
import unittest
import zlib
from pathlib import Path
from tempfile import TemporaryDirectory


SERVER = Path(__file__).with_name("gaw_mcp.py")
NATIVE = os.environ.get("GAW_TEST_BIN")


def request(ident, method, **params):
    return {"jsonrpc": "2.0", "id": ident, "method": method, "params": params}


def call(ident, name, **arguments):
    return request(ident, "tools/call", name=name, arguments=arguments)


def png(path, color, scanline):
    def chunk(tag, data):
        complete = tag + data
        return struct.pack(">I", len(data)) + complete + struct.pack(">I", zlib.crc32(complete))

    header = struct.pack(">IIBBBBB", 2, 1, 8, color, 0, 0, 0)
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
                     + chunk(b"IDAT", zlib.compress(b"\x00" + bytes(scanline))) + chunk(b"IEND", b""))


class McpTest(unittest.TestCase):
    def exchange(self, root, messages, native=None, launch=()):
        argv = [sys.executable, "-B", str(SERVER), "--root", str(root)]
        if native:
            argv.extend(["--gaw", native])
        argv.extend(launch)
        transcript = "\n".join(map(json.dumps, messages)) + "\n"
        process = subprocess.run(argv, input=transcript, capture_output=True, text=True, timeout=30)
        self.assertEqual(process.returncode, 0, process.stderr)
        return {row["id"]: row for row in map(json.loads, process.stdout.splitlines())}

    def test_discovery_and_project_path_scope(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "a.png").touch()
            replies = self.exchange(root, [
                request(1, "initialize", protocolVersion="2025-11-25"),
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
                request(2, "tools/list"),
                call(3, "gaw_texture_mask_check", before="a.png", after="a.png", mask="../private.png"),
                call(4, "gaw_extract_texture", model="a.png", image_index=0, output="a.png"),
                call(5, "gaw_audio_loop", audio="a.png", executable="unexpected"),
                call(6, "gaw_ffix_search", query="fixture", library="third-party"),
            ])
            self.assertEqual(replies[1]["result"]["protocolVersion"], "2025-11-25")
            self.assertEqual(len(replies), 6)
            listed = {tool["name"] for tool in replies[2]["result"]["tools"]}
            self.assertTrue({"gaw_texture_mask_check", "gaw_face_fit_setup", "gaw_face_fit",
                             "gaw_audio_loop", "gaw_audio_rank", "gaw_audio_profile",
                             "gaw_audio_restore_check"} <= listed)
            for i in (3, 4, 5, 6):
                self.assertTrue(replies[i]["result"]["isError"])

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_stdio_returns_a_native_policy_violation_as_data(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            png(root / "before.png", 6, [25, 50, 75, 255] * 2)
            png(root / "after.png", 6, [25, 50, 75, 255, 100, 50, 75, 255])
            png(root / "mask.png", 0, [255, 0])
            reply = self.exchange(root, [
                call(1, "gaw_texture_mask_check", before="before.png", after="after.png", mask="mask.png"),
            ], NATIVE)
            result = reply[1]["result"]["structuredContent"]
            self.assertEqual(result["exit_code"], 2)
            self.assertEqual(result["report"]["changed_outside_mask"], {"pixels": 1, "bbox": [1, 0, 2, 1]})

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_native_request_and_pattern_reports(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "request.json").write_text('{"note":"fixture paint request"}')
            fixture = runpy.run_path(str(SERVER.parent / "prop_portability/make_fixture.py"))
            (root / "fixture.glb").write_bytes(fixture["model_bytes"]())
            reply = self.exchange(root, [
                call(1, "gaw_request", request="request.json"),
                call(2, "gaw_pattern", model="fixture.glb", output="pattern", size=256),
            ], NATIVE)
            requested = reply[1]["result"]["structuredContent"]
            self.assertEqual(requested["report"]["note"], "fixture paint request")
            layout = reply[2]["result"]["structuredContent"]
            self.assertTrue(layout["report"]["passed"])

    @unittest.skipUnless(NATIVE, "Set GAW_TEST_BIN to a built gaw executable")
    def test_ffix_queries_use_the_library_chosen_at_launch(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            index = root / "library/index"
            index.mkdir(parents=True)
            (index / "query.py").write_text(
                "import json, os, sys\n"
                "action = sys.argv[2]\n"
                "entry = {'action': action, 'read_only': os.environ['FFIX_REFERENCE_READ_ONLY']}\n"
                "print(json.dumps([entry] if action == 'search' else entry))\n",
                encoding="utf-8",
            )
            replies = self.exchange(root, [
                call(1, "gaw_ffix_search", query="fixture"),
                call(2, "gaw_ffix_field", id="1"),
                call(3, "gaw_ffix_model", key="2"),
            ], NATIVE, launch=("--ffix-library", str(index.parent)))
            for ident, action in enumerate(("search", "field", "model"), start=1):
                report = replies[ident]["result"]["structuredContent"]["report"]
                self.assertEqual(report[0] if action == "search" else report,
                                 {"action": action, "read_only": "1"})


if __name__ == "__main__":
    unittest.main()
