import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

/* Controlled replay, not an invocation of the production scheduler. Each
run/anchor has its own cache and one request worker. CSV timings are inputs. */
const [header, ...lines] = readFileSync(
  new URL("language-audit-candidates-2026-12-04.csv", import.meta.url),
  "utf8",
)
  .trim()
  .split(/\r?\n/)
  .map((line) => line.split(";"));
const groups = new Map();
for (const fields of lines) {
  assert.equal(fields.length, header.length);
  const row = Object.fromEntries(header.map((key, index) => [key, fields[index]]));
  // Instrumental anchors bypass mandatory lookups.
  if (row.anchor.startsWith("Claude Debussy")) continue;
  const key = `${row.run}: ${row.anchor}`;
  if (!groups.has(key)) groups.set(key, []);
  groups.get(key).push(row);
}

/* The audit records outcomes, not retrieval subtypes such as NoMatch versus
AmbiguousMatch. Preserve only labels directly present in its source_result;
do not infer missing distinctions from HTTP status or gate rejection. */
const auditRows = lines.map((fields) =>
  Object.fromEntries(header.map((key, index) => [key, fields[index]])),
);
const outcomeCounts = Object.fromEntries(
  [...new Set(auditRows.map((row) => row.source_result))]
    .sort()
    .map((outcome) => [outcome, auditRows.filter((row) => row.source_result === outcome).length]),
);
console.log(
  JSON.stringify({
    evidence: "source CSV labels only; not retrieval scenario classification",
    audit_rows: auditRows.length,
    distinct_tracks: new Set(auditRows.map((row) => row.canonical_key)).size,
    source_result_counts: outcomeCounts,
    unsupported_scenario_counts: [
      "NoMatch",
      "AmbiguousMatch",
      "NoLyrics",
      "LowConfidence",
      "TemporaryError",
    ].filter((name) => !(name in outcomeCounts)),
    alternative_lookup: "not measured: CSV has no alternative-query identity evidence or outcome",
  }),
);

const retention = 512;
// Replay uses a fixed per-group quota, not the production outstanding limit.
const budget = 3;
function replay(rows, warm, revised) {
  // Controlled current-queue and cooldown fixtures; not inferred from CSV.
  const excluded = new Set([rows[0].canonical_key, rows[2].canonical_key]);
  const eligible = rows.filter((row) => !excluded.has(row.canonical_key));
  const cache = new Set(warm ? [eligible.at(-1).provider_track_id] : []);
  // oxlint-disable-next-line eslint/no-unmodified-loop-condition -- 'warm' is an invariant guard; 'i' is the loop counter
  for (let i = cache.size; warm && i < retention; i++) cache.add(`unrelated:${i}`);
  const hits = eligible.filter((row) => cache.has(row.provider_track_id));
  const compatible = (row) => row.gate_decision.startsWith("allow");
  const pending = (revised ? eligible : rows).filter((row) => !cache.has(row.provider_track_id));
  const scheduled = pending.slice(0, revised ? budget : Math.min(budget, retention - cache.size));
  let elapsed = 0;
  let first = hits.some(compatible) ? 0 : null;
  let firstNew = null;
  let resolved = 0;
  for (const row of scheduled) {
    elapsed += Number(row.latency_ms);
    if (!excluded.has(row.canonical_key) && compatible(row)) {
      first ??= elapsed;
      firstNew ??= elapsed;
      resolved++;
    }
  }
  return {
    base_eligible: eligible.length,
    scheduled: scheduled.length,
    scheduled_base_eligible: scheduled.filter((row) => !excluded.has(row.canonical_key)).length,
    wasted_exclusions: scheduled.filter((row) => excluded.has(row.canonical_key)).length,
    first_compatible_ms: first,
    first_new_compatible_ms: firstNew,
    requests: scheduled.length,
    compatible_resolved: resolved,
    cache_hits: hits.length,
    peak_outstanding: scheduled.length,
  };
}

for (const warm of [false, true]) {
  for (const revised of [false, true]) {
    const results = [...groups.values()].map((rows) => replay(rows, warm, revised));
    const sum = (field) => results.reduce((n, result) => n + result[field], 0);
    const base = sum("base_eligible");
    const resolved = sum("compatible_resolved");
    console.log(
      JSON.stringify({
        cache: warm ? "full" : "cold",
        scheduler: revised ? "after" : "before",
        groups: results.length,
        scheduled_over_base_eligible: `${sum("scheduled_base_eligible")}/${base}`,
        scheduled_total: sum("scheduled"),
        wasted_exclusions: sum("wasted_exclusions"),
        first_compatible_ms_by_group: results.map((r) => r.first_compatible_ms),
        first_new_compatible_ms_by_group: results.map((r) => r.first_new_compatible_ms),
        compatible_resolved: resolved,
        requests_per_compatible: resolved ? sum("requests") / resolved : null,
        cache_hit_ratio: `${sum("cache_hits")}/${base}`,
        peak_outstanding: Math.max(...results.map((r) => r.peak_outstanding)),
      }),
    );
  }
}
