// Usage: node bench/cpu/summarize-cpu.mjs cpu.jsonl START_UTC END_UTC
import { readFileSync } from "node:fs";

const [, , path, start, end] = process.argv;
const from = Date.parse(start);
const to = Date.parse(end);
if (!path || !Number.isFinite(from) || !Number.isFinite(to) || to <= from) {
  throw new Error("Expected CPU JSONL path and an increasing UTC time range");
}
const rows = readFileSync(path, "utf8")
  .split(/\r?\n/)
  .filter(Boolean)
  .map(JSON.parse)
  .filter((row) => row.type === "sample" && row.root_present);
let seconds = 0;
const totals = new Map();
const samples = [];
for (const row of rows) {
  const finish = Date.parse(row.timestamp_utc);
  const begin = finish - row.interval_seconds * 1000;
  const overlap = Math.max(0, Math.min(to, finish) - Math.max(from, begin)) / 1000;
  if (!overlap) continue;
  seconds += overlap;
  samples.push(row.cpu_percent);
  for (const process of row.processes) {
    const group = process.name === "bezdna.exe" ? "backend" : "webview";
    totals.set(group, (totals.get(group) ?? 0) + process.cpu_percent * overlap);
  }
}
if (!seconds) throw new Error("No CPU samples overlap the requested range");
const backend = (totals.get("backend") ?? 0) / seconds;
const webview = (totals.get("webview") ?? 0) / seconds;
console.log(
  JSON.stringify({
    from: start,
    to: end,
    covered_seconds: seconds,
    samples: samples.length,
    backend_percent: backend,
    webview_percent: webview,
    total_percent: backend + webview,
    peak_sample_percent: Math.max(...samples),
  }),
);
