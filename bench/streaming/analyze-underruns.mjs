import { readFileSync } from "node:fs";

const rows = readFileSync(process.argv[2] ?? "bench/results/playback.jsonl", "utf8")
  .split(/\r?\n/).filter(Boolean).map((l) => { try { return JSON.parse(l); } catch { return null; } })
  .filter(Boolean);

const underruns = rows.filter((r) => r.event === "underrun_end");
const groups = new Map();
const detail = [];
for (const u of underruns) {
  const from = u.timestamp_unix_ms - 3000;
  const win = rows.filter((r) => r.timestamp_unix_ms >= from && r.timestamp_unix_ms <= u.timestamp_unix_ms);
  const seek = win.filter((r) => r.event === "seek_requested").at(-1);
  const ready = win.filter((r) => r.event === "playback_ready").at(-1);
  const pause = win.filter((r) => r.event === "pause" || r.event === "resume").at(-1);
  const ranges = win.filter((r) => r.event === "http_range");
  const maxRange = ranges.reduce((m, r) => Math.max(m, r.elapsed_ms ?? 0), 0);
  const inputErr = win.filter((r) => r.event === "input_error").length;
  const snaps = win.filter((r) => r.event === "pcm_snapshot");
  const minBuf = snaps.reduce((m, r) => Math.min(m, r.buffered_samples ?? Infinity), Infinity);
  let group = "unknown";
  if (seek && u.timestamp_unix_ms - seek.timestamp_unix_ms < 1500) group = "after seek";
  else if (ready && u.timestamp_unix_ms - ready.timestamp_unix_ms < 2500) group = "track start";
  else if (maxRange >= 400) group = "long range";
  else if (pause) group = "after pause/resume";
  const g = groups.get(group) ?? { n: 0, total: 0, max: 0 };
  g.n++; g.total += u.duration_ms; g.max = Math.max(g.max, u.duration_ms);
  groups.set(group, g);
  detail.push({ t: u.timestamp_unix_ms, dur: u.duration_ms, group, maxRange, inputErr, minBuf: Number.isFinite(minBuf) ? minBuf : null, seek: seek?.timestamp_unix_ms, ready: ready?.timestamp_unix_ms });
}
console.log("group | count | total_ms | max_ms");
for (const [k, v] of groups) console.log(`${k} | ${v.n} | ${v.total} | ${v.max}`);
console.log("\nunderrun detail (t, dur, group, maxRange, inputErr, minBuf, seekAgo, readyAgo)");
for (const d of detail) console.log(`${d.t} ${d.dur} ${d.group} range=${d.maxRange} inputErr=${d.inputErr} minBuf=${d.minBuf} seekAgo=${d.seek ? d.t - d.seek : "-"} readyAgo=${d.ready ? d.t - d.ready : "-"}`);