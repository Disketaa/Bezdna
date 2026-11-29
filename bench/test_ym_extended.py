import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, "bench")
import ym_extended


class Response:
    status_code = 206
    headers = {"Content-Range": "bytes 0-1023/10000"}

    def __init__(self):
        self.closed = False

    def iter_content(self, size):
        yield b"x" * min(size, 1024)

    def close(self):
        self.closed = True


class ExtendedBenchmarkTests(unittest.TestCase):
    def test_track_panel_and_repeat_set_sizes(self):
        self.assertGreaterEqual(len(ym_extended.TRACKS), 40)
        self.assertLessEqual(len(ym_extended.TRACKS), 60)
        self.assertEqual(len(ym_extended.STABILITY), 4)
        self.assertEqual(len({(a, t) for a, t, _, _ in ym_extended.TRACKS}), len(ym_extended.TRACKS))

    def test_range_probe_reads_only_first_bytes_and_detects_206(self):
        response = Response()
        with patch("requests.get", return_value=response) as get:
            result = ym_extended.range_probe("https://example.invalid/stream", 2)
        self.assertTrue(result["range_supported"])
        self.assertEqual(result["first_bytes"], 1024)
        self.assertEqual(get.call_args.kwargs["headers"]["Range"], "bytes=0-1023")
        self.assertTrue(response.closed)

    def test_version_and_unadvertised_ttl(self):
        self.assertEqual(ym_extended.version_tag("A Forest (Tree Mix)", "", "rare remix"), "remix")
        self.assertIsNone(ym_extended.link_ttl("https://example.invalid/stream/path"))


if __name__ == "__main__":
    unittest.main()
