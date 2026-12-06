import contextlib
import io
import json
import os
import tempfile
import unittest
from unittest.mock import patch

import analyze


class TraceTests(unittest.TestCase):
    def test_overlap_and_unmatched(self):
        data = [
            {
                "ph": "M",
                "pid": 1,
                "tid": 2,
                "name": "thread_name",
                "args": {"name": "CrRendererMain"},
            },
            {"ph": "X", "pid": 1, "tid": 2, "ts": 0, "dur": 100, "name": "RunTask"},
            {"ph": "X", "pid": 1, "tid": 2, "ts": 10, "dur": 50, "name": "UpdateLayoutTree"},
            {
                "ph": "X",
                "pid": 1,
                "tid": 2,
                "ts": 30,
                "dur": 50,
                "name": "FunctionCall",
                "args": {"data": {"functionName": "secret?token=secret"}},
            },
            {"ph": "B", "pid": 1, "tid": 2, "ts": 40, "name": "Layout"},
            {"ph": "E", "pid": 1, "tid": 2, "ts": 50},
            {"ph": "E", "pid": 1, "tid": 2, "ts": 90},
        ]
        with patch.object(analyze, "events", side_effect=lambda _: iter(data)):
            result = analyze.analyze("unused")
            output = io.StringIO()
            with patch("sys.argv", ["analyze.py", "unused"]), contextlib.redirect_stdout(output):
                self.assertEqual(analyze.main(), 0)
        self.assertEqual(result["totals"]["Style"], 20)
        self.assertEqual(result["totals"]["Script"], 40)
        self.assertEqual(result["totals"]["Layout"], 10)
        self.assertEqual(result["totals"]["Other events"], 30)
        self.assertEqual(sum(result["totals"].values()), 100)
        self.assertEqual(result["unmatched"], 1)
        self.assertIn("secret?token=secret", output.getvalue())

    def test_incremental_json_and_missing_array(self):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "trace.json")
            with open(path, "w", encoding="utf-8") as stream:
                json.dump(
                    {"metadata": "traceEvents", "traceEvents": [{"name": "a"}, {"name": "b"}]},
                    stream,
                )
            self.assertEqual([e["name"] for e in analyze.events(path)], ["a", "b"])
            with open(path, "w", encoding="utf-8") as stream:
                json.dump({"metadata": {}}, stream)
            with self.assertRaises(ValueError):
                list(analyze.events(path))

    def test_one_pass_matches_fallbacks(self):
        metadata = {
            "ph": "M",
            "pid": 1,
            "tid": 2,
            "name": "thread_name",
            "args": {"name": "CrRendererMain"},
        }
        timed = [
            {"ph": "X", "pid": 1, "tid": 2, "ts": 0, "dur": 100, "name": "RunTask"},
            {"ph": "X", "pid": 1, "tid": 2, "ts": 10, "dur": 20, "name": "UpdateLayoutTree"},
        ]
        with patch.object(
            analyze, "events", side_effect=lambda _: iter([metadata] + timed)
        ) as source:
            one_pass = analyze.analyze("unused")
            self.assertEqual(source.call_count, 1)
        with patch.object(
            analyze, "events", side_effect=lambda _: iter(timed + [metadata])
        ) as source:
            late = analyze.analyze("unused")
            self.assertEqual(source.call_count, 2)
        with (
            patch.object(analyze, "MAX_CACHED_INTERVALS", 1),
            patch.object(
                analyze, "events", side_effect=lambda _: iter([metadata] + timed)
            ) as source,
        ):
            limited = analyze.analyze("unused")
            self.assertEqual(source.call_count, 2)
        for result in (late, limited):
            for key in ("totals", "layout_count", "layout_time", "selected", "start", "end"):
                self.assertEqual(one_pass[key], result[key])

    def test_large_event_crosses_buffer_boundary(self):
        data = [{"name": "a", "args": {"text": "x" * 1100000 + '\\"'}}, {"name": "b"}]
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "trace.json")
            with open(path, "w", encoding="utf-8-sig") as stream:
                json.dump({"traceEvents": data}, stream, indent=2)
            self.assertEqual(list(analyze.events(path)), data)

    def test_window_uses_selected_thread_only(self):
        data = [
            {
                "ph": "M",
                "pid": 1,
                "tid": 2,
                "name": "thread_name",
                "args": {"name": "CrRendererMain"},
            },
            {"ph": "X", "pid": 1, "tid": 2, "ts": 100, "dur": 100, "name": "RunTask"},
            {"ph": "X", "pid": 1, "tid": 3, "ts": 0, "dur": 1000, "name": "Other"},
        ]
        with patch.object(analyze, "events", side_effect=lambda _: iter(data)):
            result = analyze.analyze("unused")
        self.assertEqual((result["start"], result["end"]), (100, 200))
        self.assertEqual(sum(result["totals"].values()), 100)

    def test_inclusive_rank_frame_rates_and_gpu_unavailable(self):
        data = [
            {
                "ph": "M",
                "pid": 1,
                "tid": 2,
                "name": "thread_name",
                "args": {"name": "CrRendererMain"},
            },
            {"ph": "X", "pid": 1, "tid": 2, "ts": 0, "dur": 1000000, "name": "RunTask"},
            {
                "ph": "X",
                "pid": 1,
                "tid": 2,
                "ts": 100,
                "dur": 100000,
                "name": "FunctionCall",
                "args": {"data": {"functionName": "outer", "url": "a.js"}},
            },
            {
                "ph": "X",
                "pid": 1,
                "tid": 2,
                "ts": 200,
                "dur": 90000,
                "name": "FunctionCall",
                "args": {"data": {"functionName": "inner"}},
            },
            {
                "ph": "X",
                "pid": 1,
                "tid": 2,
                "ts": 300,
                "dur": 1000,
                "name": "FunctionCall",
                "args": {"data": {"functionName": "outer", "url": "b.js"}},
            },
            {"ph": "X", "pid": 1, "tid": 2, "ts": 1000, "dur": 100, "name": "BeginFrame"},
            {"ph": "B", "pid": 1, "tid": 2, "ts": 2000, "name": "DrawFrame"},
            {"ph": "E", "pid": 1, "tid": 2, "ts": 2100},
            {"ph": "X", "pid": 1, "tid": 2, "ts": 3000, "dur": 100, "name": "DrawFrame"},
            {"ph": "M", "pid": 1, "tid": 3, "name": "thread_name", "args": {"name": "CrGpuMain"}},
            {"ph": "X", "pid": 1, "tid": 3, "ts": 0, "dur": 1000000, "name": "GPU work"},
            {"ph": "X", "pid": 1, "tid": 3, "ts": 1, "dur": 999999, "name": "nested GPU work"},
        ]
        with patch.object(analyze, "events", side_effect=lambda _: iter(data)):
            result = analyze.analyze("unused")
            output = io.StringIO()
            with patch("sys.argv", ["analyze.py", "unused"]), contextlib.redirect_stdout(output):
                self.assertEqual(analyze.main(), 0)
        self.assertEqual(
            result["frame_events"], [(1000, "BeginFrame"), (2000, "DrawFrame"), (3000, "DrawFrame")]
        )
        self.assertEqual(result["function_details"]["outer"][:2], [2, 101000])
        report = output.getvalue()
        self.assertIn("top-10 by inclusive wall time (grouped by functionName", report)
        self.assertLess(report.index("1. outer"), report.index("2. inner"))
        self.assertIn("BeginFrame: 1 events, 1.00 events/s", report)
        self.assertIn("DrawFrame: 2 events, 2.00 events/s", report)
        self.assertIn("Commit: 0 events, 0.00 events/s", report)
        self.assertIn("FPS: N/A", report)
        self.assertIn("GPU utilization: N/A (no hardware utilization data)", report)
        self.assertIn("overlapping durations are non-additive", report)
        self.assertNotIn("self-time", report)
        self.assertNotIn("per frame", report)
        self.assertNotIn("GPU thread busy", report)


if __name__ == "__main__":
    unittest.main()
