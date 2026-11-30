// Usage: node bench/streaming/analyze-trace.mjs trace.json [trace.json ...]
import { createReadStream } from "node:fs";
import { pathToFileURL } from "node:url";
import chain from "stream-chain";
import { parser } from "stream-json";
import { pick } from "stream-json/filters/pick.js";
import { streamArray } from "stream-json/streamers/stream-array.js";

async function* events(path) {
  const pipeline = chain([createReadStream(path), parser(), pick({ filter: "traceEvents" }), streamArray()]);
  for await (const item of pipeline) yield item.value;
}

const key = (e) => `${e.pid}:${e.tid}`;
const ms = (us) => (us / 1000).toFixed(2);
const categories = new Map([
  ["FunctionCall", "Script"], ["EvaluateScript", "Script"], ["v8.compile", "Script"],
  ["EventDispatch", "Script"], ["TimerFire", "Script"], ["FireAnimationFrame", "Script"],
  ["UpdateLayoutTree", "Style"], ["Layout", "Layout"],
  ["Paint", "Paint"], ["PrePaint", "Paint"], ["RasterTask", "Paint"],
  ["CompositeLayers", "Rendering"], ["UpdateLayer", "Rendering"],
  ["MinorGC", "GC"], ["MajorGC", "GC"], ["V8.GCScavenger", "GC"], ["V8.GCIncrementalMarking", "GC"],
]);

export async function analyze(path) {
  const threads = new Set(), taskTime = new Map();
  let start = Infinity, end = -Infinity, count = 0;
  for await (const e of events(path)) {
    count++;
    if (e.ph === "M" && e.name === "thread_name" && e.args?.name === "CrRendererMain") threads.add(key(e));
    if (e.ph !== "M" && Number.isFinite(e.ts)) {
      start = Math.min(start, e.ts);
      end = Math.max(end, e.ts + (e.ph === "X" && Number.isFinite(e.dur) && e.dur > 0 ? e.dur : 0));
    }
    if (e.name === "RunTask" && e.ph === "X" && Number.isFinite(e.dur) && e.dur > 0) {
      taskTime.set(key(e), (taskTime.get(key(e)) ?? 0) + e.dur);
    }
  }
  if (!count || !Number.isFinite(start) || end <= start) throw new Error("No timed trace events");
  if (!threads.size) throw new Error("No CrRendererMain thread metadata");
  const selected = [...threads].sort((a, b) => (taskTime.get(b) ?? 0) - (taskTime.get(a) ?? 0) || a.localeCompare(b))[0];
  const raw = [];
  for await (const e of events(path)) {
    if (key(e) !== selected || !Number.isFinite(e.ts)) continue;
    if (e.ph === "X" && Number.isFinite(e.dur) && e.dur > 0) {
      raw.push({ start: e.ts, end: e.ts + e.dur, name: e.name, fn: e.name === "FunctionCall" ? String(e.args?.data?.functionName ?? "") : "" });
    } else if (e.ph === "B" || e.ph === "E") {
      raw.push({ start: e.ts, phase: e.ph, name: e.name, fn: e.name === "FunctionCall" ? String(e.args?.data?.functionName ?? "") : "" });
    }
  }
  raw.sort((a, b) => a.start - b.start);
  const intervals = [], stack = [];
  let unmatched = 0;
  for (const e of raw) {
    if (e.phase === "B") stack.push(e);
    else if (e.phase === "E") {
      const begin = stack.pop();
      if (begin && e.start > begin.start) intervals.push({ ...begin, end: e.start });
      else unmatched++;
    } else intervals.push(e);
  }
  unmatched += stack.length;
  const points = [], functions = new Map(), longTasks = [];
  let layoutCount = 0, layoutInclusive = 0;
  for (const e of intervals) {
    e.category = categories.get(e.name) ?? "Other events";
    e.active = false;
    points.push({ t: e.start, event: e, begin: true }, { t: e.end, event: e, begin: false });
    const duration = e.end - e.start;
    if (e.name === "UpdateLayoutTree") { layoutCount++; layoutInclusive += duration; }
    if (e.name === "FunctionCall") {
      const f = functions.get(e.fn) ?? { count: 0, duration: 0 };
      f.count++; f.duration += duration; functions.set(e.fn, f);
    }
    if (e.name === "RunTask" && duration > 50000) longTasks.push({ at: e.start - start, duration });
  }
  // For overlaps, the latest-starting interval wins; ties favor the earliest end.
  points.sort((a, b) => a.t - b.t || Number(a.begin) - Number(b.begin));
  const heap = [], totals = new Map();
  const higher = (a, b) => a.start > b.start || (a.start === b.start && a.end < b.end);
  function push(e) {
    heap.push(e);
    let i = heap.length - 1;
    while (i > 0) { const p = (i - 1) >> 1; if (!higher(heap[i], heap[p])) break; [heap[i], heap[p]] = [heap[p], heap[i]]; i = p; }
  }
  function pop() {
    const last = heap.pop();
    if (!heap.length) return;
    heap[0] = last;
    let i = 0;
    for (;;) { let best = i, l = i * 2 + 1, r = l + 1; if (l < heap.length && higher(heap[l], heap[best])) best = l; if (r < heap.length && higher(heap[r], heap[best])) best = r; if (best === i) break; [heap[i], heap[best]] = [heap[best], heap[i]]; i = best; }
  }
  let previous = start;
  for (const point of points) {
    while (heap.length && !heap[0].active) pop();
    const category = heap[0]?.category ?? "No event";
    totals.set(category, (totals.get(category) ?? 0) + point.t - previous);
    point.event.active = point.begin;
    if (point.begin) push(point.event);
    previous = point.t;
  }
  totals.set("No event", (totals.get("No event") ?? 0) + end - previous);
  return { start, end, selected, threadCount: threads.size, totals, layoutCount, layoutInclusive, functions: [...functions.values()].sort ( (a, b) => b.count - a.count || b.duration - a.duration), longTasks: longTasks.sort((a, b) => b.duration - a.duration), unmatched };
}

function print(result, index) {
  const { start, end, selected, threadCount, totals, layoutCount, layoutInclusive, functions, longTasks, unmatched } = result;
  console.log(`Trace ${index}: duration ${ms(end - start)} ms; renderer main pid:tid ${selected} (${threadCount} candidates; greatest sum of complete RunTask durations)`);
  console.log("Exclusive wall time, latest-starting active synchronous X/B/E event; fixed name mapping, not Chrome DevTools categories or CPU time:");
  for (const [name, value] of [...totals].sort((a, b) => b[1] - a[1])) console.log(`  ${name}: ${ms(value)} ms (${(value / (end - start) * 100).toFixed(1)}%)`);
  console.log(`UpdateLayoutTree: ${layoutCount} events, ${ms(layoutInclusive)} ms inclusive, ${ms(totals.get("Style") ?? 0)} ms Style exclusive (includes other mapped style events if any)`);
  console.log("FunctionCall by functionName only, inclusive time; anonymous per-trace labels, no source locations:");
  functions.slice(0, 10).forEach((f, i) => console.log(`  F${i + 1}: ${f.count} calls, ${ms(f.duration)} ms inclusive`));
  console.log(`Long tasks: ${longTasks.length} RunTask intervals > 50 ms, inclusive; top 10 (offset from trace start):`);
  longTasks.slice(0, 10).forEach((t) => console.log(`  +${ms(t.at)} ms: ${ms(t.duration)} ms`));
  if (unmatched) console.log(`Unmatched B/E events ignored: ${unmatched}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const paths = process.argv.slice(2);
  if (!paths.length) { console.error("Usage: node bench/streaming/analyze-trace.mjs trace.json [trace.json ...]"); process.exitCode = 1; }
  for (let i = 0; i < paths.length; i++) {
    try { print(await analyze(paths[i]), i + 1); }
    catch { console.error(`Trace ${i + 1}: failed to read or analyze (expected Chrome JSON with traceEvents and renderer metadata)`); process.exitCode = 1; }
  }
}
