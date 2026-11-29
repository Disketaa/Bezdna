import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import audio_benchmark as bench


class BenchmarkTests(unittest.TestCase):
    def test_classification(self):
        classify = bench.classify
        self.assertEqual(classify(200, 203, True, False, True, 128000), "full")
        self.assertEqual(classify(200, 203.01, True, False, True, 128000), "other_version")
        self.assertEqual(classify(200, 215, True, False, True, 128000), "other_version")
        self.assertEqual(classify(200, 215.01, True, False, True, 128000), "truncated")
        self.assertEqual(classify(40, 200, False, False, True, 128000), "preview")
        self.assertEqual(classify(200, 200, False, False, True, 128000), "error")
        self.assertEqual(classify(200, 200, True, False, False, 128000), "error")
        self.assertEqual(classify(200, 200, True, True, True, 128000), "other_version")

    def test_matching(self):
        self.assertTrue(bench.matches("Eminem", "Stan", {"title": "Eminem - Stan"}))
        self.assertFalse(bench.matches("Eminem", "Stan", {"title": "Eminem - Stanza"}))
        self.assertFalse(bench.matches("Eminem", "Stan", {"title": "Stan", "uploader": "someone"}))

    def test_missing_dependencies(self):
        args = ("Eminem", "Stan")
        self.assertEqual(bench.measure(*args, "D3", "http://proxy", None, 1, {}, None, False)["error"], "bgutil_plugin_or_http_server_unavailable")
        self.assertEqual(bench.measure(*args, "D4", "http://proxy", None, 1, {}, None, False)["error"], "cookies_missing")

    def test_pipeline_and_cleanup(self):
        calls = []
        paths = []

        def fake_process(cmd, timeout, env, capture_diagnostics=False):
            calls.append(cmd)
            if "yt_dlp" in cmd:
                path = Path(cmd[cmd.index("-o") + 1].replace("%(ext)s", "m4a"))
                path.write_bytes(b"audio")
                paths.append(path)
                return 0, json.dumps({"id": "test_id", "title": "Eminem - Stan"}).encode(), b"[pot:bgutil:http] Generating a gvs PO Token"
            if cmd[0] == "probe":
                return 0, json.dumps({"streams": [{"codec_type": "audio", "duration": "200", "bit_rate": "128000"}]}).encode(), None
            return 0, b"", None

        with tempfile.TemporaryDirectory() as directory:
            cookies = Path(directory) / "cookies.txt"
            cookies.touch()
            with patch.object(bench, "run_process", side_effect=fake_process):
                for variant in bench.VARIANTS:
                    result = bench.measure("Eminem", "Stan", variant, "http://proxy", str(cookies), 5,
                                           {"ffprobe": "probe", "ffmpeg": "decode"}, {"duration_seconds": 200, "track_id": 1}, True)
                    self.assertEqual(result["status"], "full")
                    self.assertTrue({"variant", "track", "status", "latency_ms", "error"} <= result.keys())
            commands = [cmd for cmd in calls if "yt_dlp" in cmd]
            self.assertEqual(len(commands), 5)
            self.assertNotIn("--extractor-args", commands[1])
            self.assertIn("youtube:player_client=android_vr", commands[2])
            self.assertIn("youtube:player_client=mweb", commands[3])
            self.assertNotIn("--cookies", commands[3])
            self.assertIn("--cookies", commands[4])
            self.assertTrue(all(not path.exists() for path in paths))

    def test_no_token_never_full(self):
        with patch.object(bench, "run_process", return_value=(0, b"{}", b"")):
            result = bench.measure("Eminem", "Stan", "D3", "http://proxy", None, 5, {}, {"duration_seconds": 200}, True)
        self.assertEqual(result["error"], "bgutil_token_generation_not_confirmed")
        self.assertNotEqual(result["status"], "full")

    def test_track_list(self):
        self.assertEqual(len(bench.TRACKS), 12)
        self.assertEqual(len(bench.TRACKS[:10]), 10)


if __name__ == "__main__":
    unittest.main()
