import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import { analyze } from "./analyze-trace.mjs";

test("exclusive overlap, B/E pairing, renderer selection and private output", async () => {
  const dir = await mkdtemp(join(tmpdir(), "trace-test-"));
  const path = join(dir, "secret-path.json");
  const event = (name, ts, dur, extra = {}) => ({ pid: 1, tid: 2, ph: "X", name, ts, dur, ...extra });
  const traceEvents = [
    { ph: "M", name: "thread_name", pid: 1, tid: 2, args: { name: "CrRendererMain" } },
    { ph: "M", name: "thread_name", pid: 3, tid: 4, args: { name: "CrRendererMain" } },
    event("RunTask", 0, 100000),
    event("UpdateLayoutTree", 10000, 30000),
    event("FunctionCall", 20000, 30000, { args: { data: { functionName: "secretFunction", url: "https://secret.invalid/?token=SECRET" } } }),
    { pid: 1, tid: 2, ph: "B", name: "Layout", ts: 60000 },
    { pid: 1, tid: 2, ph: "E", ts: 80000 },
    event("RunTask", 0, 1000, { pid: 3, tid: 4 }),
    { pid: 8, tid: 9, ph: "I", ts: 120000 },
  ];
  try {
    await writeFile(path, JSON.stringify({ traceEvents }));
    const result = await analyze(path);
    assert.equal(result.selected, "1:2");
    assert.equal(result.end - result.start, 120000);
    assert.equal(result.totals.get("Other events"), 40000);
    assert.equal(result.totals.get("Style"), 10000);
    assert.equal(result.totals.get("Script"), 30000);
    assert.equal(result.totals.get("Layout"), 20000);
    assert.equal(result.totals.get("No event"), 20000);
    assert.equal([...result.totals.values()].reduce((a, b) => a + b, 0), 120000);
    assert.equal(result.layoutInclusive, 30000);
    assert.equal(result.longTasks.length, 1);
    const output = execFileSync(process.execPath, ["bench/streaming/analyze-trace.mjs", path, path], { encoding: "utf8" });
    assert.match(output, /F1: 1 calls/);
    assert.match(output, /Trace 2: duration/);
    assert.doesNotMatch(output, /secret|token|https/i);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
